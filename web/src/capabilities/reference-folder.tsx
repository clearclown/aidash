import { useState } from "react";
import { Alert, Hint, Loading } from "../components/patterns";
import { Button } from "../components/ui/button";
import { Input } from "../components/ui/input";
import { apiFetch } from "../transport";
import { Field, useI18n } from "../ui";
import { post } from "./client";
import { uploadFile, whenRateAllows } from "../uploads";
import {
  folderFiles,
  mergeReferences,
  pagesWithoutTextNotice,
  skippedPagesNotice,
  type FolderFile,
} from "./reference-folder-model";

export type ReferenceEntry = {
  reference_id: string;
  digest: string;
  path: string;
};
type AddedReference = {
  reference_id: string;
  state: string;
  pages_without_text?: number[];
  skipped_pages?: number[];
  page_count?: number | null;
};
/** What `POST /api/references` answers for one finished upload. */
type Added = {
  reference: AddedReference;
  reused: boolean;
  attachment: ReferenceEntry;
};

/** How long to wait before asking again about a document being extracted. */
const EXTRACTION_POLL_MS = 2000;

/**
 * A PDF is read by the parser after the request returns; wait for its pages.
 * There is no time limit: a whole book takes as long as its pages do, and an
 * extraction the Runner cannot do yet is tried again later by the server.
 */
async function settled(reference: AddedReference) {
  let current = reference;
  while (current.state === "extracting") {
    await new Promise((resolve) => setTimeout(resolve, EXTRACTION_POLL_MS));
    current = await whenRateAllows(() =>
      apiFetch<AddedReference>(`/api/references/${reference.reference_id}`),
    );
  }
  return current;
}

/** States after which an Agent can read a Reference file. */
const READABLE = new Set(["ready", "non_extractable"]);

/** Adds a whole folder of documents and hands back entries for a Source. */
export function ReferenceFolder({
  onAdded,
}: {
  onAdded: (references: ReferenceEntry[]) => void;
}) {
  const { locale } = useI18n();
  const ja = locale === "ja-JP";
  const [files, setFiles] = useState<FolderFile<File>[]>([]);
  const [excluded, setExcluded] = useState<ReadonlySet<string>>(new Set());
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  const [notices, setNotices] = useState<string[]>([]);
  const chosen = files.filter((file) => !excluded.has(file.path));
  const add = async () => {
    setBusy(true);
    setError("");
    setNotices([]);
    let references: ReferenceEntry[] = [];
    const messages: string[] = [];
    const extracting: { path: string; reference: AddedReference }[] = [];
    try {
      // Every file is sent first, one at a time in resumable parts (tus 1.0),
      // so a folder of any size never sits in memory and an interrupted file
      // resumes; extraction then runs on the server for all of them at once.
      const added = new Map<string, string>();
      for (const { path, file } of chosen) {
        const upload_id = await uploadFile(file);
        const result = await whenRateAllows(() =>
          post<Added>("/references", { upload_id, path }),
        );
        const first = added.get(result.attachment.reference_id);
        if (first) {
          messages.push(
            ja
              ? `${path}: ${first} と同じ内容なので 1 件にまとめました。`
              : `${path}: same content as ${first}, so only that one was added.`,
          );
          continue;
        }
        added.set(result.attachment.reference_id, path);
        references = mergeReferences(references, [result.attachment]);
        extracting.push({ path, reference: result.reference });
      }
      setFiles([]);
      setExcluded(new Set());
    } catch (e) {
      setError(String(e));
    }
    // What was added stays usable, before and whatever its extraction does.
    if (references.length) onAdded(references);
    setNotices([...messages]);
    const outcomes = await Promise.allSettled(
      extracting.map(({ reference }) => settled(reference)),
    );
    outcomes.forEach((outcome, index) => {
      const { path } = extracting[index];
      if (outcome.status === "rejected") {
        messages.push(
          ja
            ? `${path}: 抽出の状態を確認できませんでした。まだ抽出中の可能性があります。後で確認してください。`
            : `${path}: its extraction could not be checked and may still be running; check it later.`,
        );
        return;
      }
      const reference = outcome.value;
      if (!READABLE.has(reference.state)) {
        messages.push(
          ja
            ? `${path}: 抽出できませんでした (${reference.state})。`
            : `${path}: extraction failed (${reference.state}).`,
        );
        return;
      }
      const notice = pagesWithoutTextNotice(
        reference.pages_without_text,
        reference.page_count,
        ja,
      );
      if (notice) messages.push(`${path}: ${notice}`);
      const skipped = skippedPagesNotice(reference.skipped_pages, ja);
      if (skipped) messages.push(`${path}: ${skipped}`);
    });
    setNotices(messages);
    setBusy(false);
  };
  return (
    <>
      <Field label={ja ? "フォルダを追加" : "Add folder"}>
        <Input
          type="file"
          aria-label={ja ? "フォルダを追加" : "Add folder"}
          disabled={busy}
          // React types omit this attribute; browsers need it to choose a folder.
          {...{ webkitdirectory: "" }}
          onChange={(e) => {
            setFiles(
              folderFiles(
                Array.from(e.target.files ?? [], (file) => ({
                  relativePath: file.webkitRelativePath,
                  size: file.size,
                  file,
                })),
              ),
            );
            setExcluded(new Set());
            setNotices([]);
            e.target.value = "";
          }}
        />
      </Field>
      {files.length > 0 && (
        <>
          <Hint>
            {ja
              ? "隠しファイルと空のファイルは除きました。秘密情報は自動で検出されません。トークンなどを含むファイルは外してください。"
              : "Hidden and empty files were left out. Secrets are not detected. Remove any file holding tokens or passwords."}
          </Hint>
          <ul>
            {files.map(({ path }) => (
              <li key={path}>
                <label>
                  <input
                    type="checkbox"
                    checked={!excluded.has(path)}
                    onChange={(e) => {
                      const next = new Set(excluded);
                      if (e.target.checked) next.delete(path);
                      else next.add(path);
                      setExcluded(next);
                    }}
                  />{" "}
                  {path}
                </label>
              </li>
            ))}
          </ul>
          <Button
            type="button"
            disabled={busy || chosen.length === 0}
            onClick={() => void add()}
          >
            {ja
              ? `${chosen.length} 件を追加`
              : `Add ${chosen.length} documents`}
          </Button>
        </>
      )}
      {busy && <Loading>{ja ? "追加しています…" : "Adding…"}</Loading>}
      {error && <Alert>{error}</Alert>}
      {notices.map((notice) => (
        <Hint key={notice} role="status">
          {notice}
        </Hint>
      ))}
    </>
  );
}
