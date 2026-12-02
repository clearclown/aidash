import { useState } from "react";
import { useQuery, useQueryClient } from "@tanstack/react-query";
import { useI18n } from "../ui";
import { registryGet } from "../generated/aidash";
import { transportGeneration } from "../transport";
import { saveDraft } from "./api";
import type { Topology } from "./document";
import { checkDocument, emptyDocument } from "./edit-model";
import { TopologyPicture } from "./picture";
export function DocumentField({
  text,
  change,
}: {
  text: string;
  change: (v: string) => void;
}) {
  const { t } = useI18n();
  const issues = checkDocument(text);
  return (
    <>
      <label className="block">
        {t("topDocument")}
        <textarea
          name="config"
          rows={18}
          className="w-full rounded border p-2 font-mono text-xs"
          value={text}
          onChange={(e) => change(e.target.value)}
        />
      </label>
      <ul aria-label={t("topChecks")}>
        {issues.map((issue, i) => (
          <li key={i}>{issue}</li>
        ))}
      </ul>
    </>
  );
}
export function SavedFields() {
  const [text, setText] = useState(() =>
    JSON.stringify(emptyDocument, null, 2),
  );
  return (
    <>
      <DocumentField text={text} change={setText} />
      {!checkDocument(text).length && (
        <TopologyPicture doc={JSON.parse(text)} />
      )}
    </>
  );
}
export function SavedPreview({
  reference,
}: {
  reference: { id: string; version: string };
}) {
  const { t } = useI18n();
  const q = useQuery({
    queryKey: [
      "topology-definition",
      transportGeneration(),
      reference.id,
      reference.version,
    ],
    queryFn: ({ signal }) =>
      registryGet(
        encodeURIComponent(reference.id),
        encodeURIComponent(reference.version),
        { signal },
      ),
    retry: false,
    gcTime: 0,
  });
  if (q.isError) return <p role="alert">{q.error.message}</p>;
  if (!q.data) return <p role="status">{t("loading")}</p>;
  return String(q.data.kind) === "topology" ? (
    <TopologyPicture doc={q.data.config as unknown as Topology} />
  ) : null;
}
export function SaveDraft({ id, revision }: { id: string; revision: number }) {
  const { t } = useI18n(),
    client = useQueryClient();
  const [busy, setBusy] = useState(false),
    [notice, setNotice] = useState("");
  return (
    <details>
      <summary>{t("topSaveDraft")}</summary>
      <form
        className="grid gap-2"
        onSubmit={async (e) => {
          e.preventDefault();
          if (busy) return;
          const data = new FormData(e.currentTarget);
          setBusy(true);
          setNotice("");
          try {
            const saved = await saveDraft(
              id,
              revision,
              String(data.get("name")),
              String(data.get("description")),
            );
            setNotice(t("saved") + " · " + saved.id + "@" + saved.version);
            void client.invalidateQueries({ queryKey: ["registry-versions"] });
          } catch (err) {
            setNotice(String(err));
          } finally {
            setBusy(false);
          }
        }}
      >
        <label>
          {t("name")}
          <input required className="ml-2 rounded border" name="name" />
        </label>
        <label>
          {t("description")}
          <textarea
            required
            className="block w-full rounded border"
            name="description"
          />
        </label>
        <button
          className="justify-self-start rounded border px-2"
          disabled={busy}
        >
          {t("topSaveDraft")}
        </button>
        {notice && <p role="status">{notice}</p>}
      </form>
    </details>
  );
}
