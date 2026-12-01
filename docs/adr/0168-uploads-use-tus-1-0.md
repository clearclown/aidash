# Uploads use tus 1.0

Decided on 2026-11-30 for #1168 (decisions 17 and 18).

Every file a person sends to Aidash arrives through one resumable upload endpoint that speaks [tus 1.0](https://tus.io/protocols/resumable-upload): the core protocol plus the creation, termination and expiration extensions. Reference files, Reference Documents, Thread Attachments and direct uploads to a Node Drive all use it. Aidash implements the protocol itself, over its Tenant blob store; it uses no third-party tus server.

- `POST /api/uploads` creates an upload. It carries `Upload-Length` and `Upload-Metadata` with the file name, the media type and the file's SHA-256.
- `HEAD /api/uploads/{id}` reports the offset. `PATCH` appends at that offset. `DELETE` removes the upload.
- Each PATCH body is at most 16 MiB. The limit protects API memory, which holds a request body whole: 128 concurrent requests × 16 MiB is the 2 GiB API memory limit (#1117). The client sends smaller parts. It does not send a smaller file.
- Each part is stored as its own Tenant blob. An upload therefore resumes on any API replica, and its bytes count against Tenant storage as soon as they arrive. A part that would pass Tenant storage is refused with `STORAGE_QUOTA`. Identical content already stored counts once, so the declared length is not checked when the upload is created.
- When the last byte arrives, the server copies the parts block by block into one object and checks its SHA-256. A mismatch removes the upload with 422, because sending the same parts again cannot fix it. The parts are then dropped. The copy runs outside the request, because a file of several gigabytes takes longer than the HTTP request limit: the request waits for it up to 10 s and otherwise answers 409 `UPLOAD_ASSEMBLING`. The client then sends an empty PATCH at the end until it gets 204; that PATCH also restarts an assembly whose replica stopped, and the maintenance sweep restarts any it finds. An upload being assembled is not waited for: `HEAD` reads it without a lock, and a request that would change it answers 409 `UPLOAD_BUSY`.
- A consumer takes a finished upload by its id: `POST /api/references`, `POST /api/threads/{id}/attachments` and `POST /api/nodes/{node}/drive/uploads`. Each consumer checks its own authority. The upload's bytes become the consumer's object without a second copy. Taking the same upload again returns the same result. Once taken, the upload no longer holds its bytes: they live as long as the consumer's object does, and the upload stays only to answer a replay until it expires.
- An unfinished upload is kept `[deployment] upload_expiry_seconds` (24 h by default) after its last part and then removed. Until then it counts against Tenant storage.
- An upload belongs to the person who started it. Every request is authorized as that person in their Tenant. Nobody else can see the upload.

The web uses `tus-js-client`.

## Considered options

- **A. tus 1.0 (chosen).** It is a stable published protocol. `tus-js-client` implements it with resume, retries and parts of a chosen size, and server-side implementation is small. It works the same on Local, S3 and GCS object storage, because the server stores the parts.
- **B. IETF Resumable Uploads ([draft-ietf-httpbis-resumable-upload-15](https://datatracker.ietf.org/doc/draft-ietf-httpbis-resumable-upload/)).** This is tus's successor, but it is still a draft. `tus-js-client` speaks only its draft-03 and draft-05, so a server built for draft-15 would have no browser client to test against. It can be added later on the same parts and assembly, once it is an RFC and a client follows it.
- **C. The previous base64 uploads/chunks/commit flow.** It had three differently shaped flows (Reference files, Drive uploads and a 16 MiB batch). It sent base64 in JSON, a third more bytes, with fixed 4 MiB chunks. The single-body Thread Attachment upload could not resume at all.
- **D. Direct-to-bucket uploads (S3 multipart or GCS resumable sessions, through signed URLs).** These keep bytes off the API, but Local object storage has no such endpoint. The server would also need to verify a part it never saw. They can be added later for S3 and GCS Deployments, as a second way to fill the same upload.
- **E. One request per file.** A 182 MB book in one request needs either a 182 MB body limit, which breaks the API memory basis, or streaming through every proxy. A dropped connection then restarts the whole file.

## Consequences

- The base64 uploads/chunks/commit flows, `POST /api/references/batch` and the single-body Thread Attachment upload are removed. `capabilities::multipart` now holds the tus rules: metadata, offsets, contiguous parts and block-by-block assembly.
- `BODY_LIMIT` (1 MiB) stays for every other route. Only `PATCH /api/uploads/{id}` gets 16 MiB.
- No upload size is fixed. Tenant storage bounds an upload, part by part, and its whole: assembly must fit what the whole adds beyond the part blobs it frees, and one Tenant's assemblies run one at a time so two cannot count the same free bytes. An assembly that finds another holding its Tenant's turn lets go of its database connection and tries again shortly, so waiting for a turn never holds a pooled connection. The parts and the whole briefly count twice while the whole is assembled. The parts already passed the storage check, so assembly is not refused for that overlap.
- `core_tus_uploads` and `core_tus_upload_parts` replace `drive_uploads` and `drive_upload_parts`. Blob collection keeps every blob that an upload or a part names.
- A Thread Attachment image or audio file larger than one part (16 MiB) is attached without decoding it for its dimensions or duration. Decoding reads the file whole into API memory. A provider that cannot take the file says so when it is sent (#1168 decision 12).
