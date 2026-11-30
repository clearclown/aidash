import { Button } from "./components/ui/button";
import { Input } from "./components/ui/input";
import { Alert, Disclosure, Group, Hint, Pre } from "./components/patterns";
import { useRef, useState } from "react";
import { Field, useI18n } from "./ui";
import type { ReferenceDocument } from "./generated/models";

// Reference Documents have no count, size, page or text caps (#1168): a set
// too large to send with every request is sent as a table of contents.
type ImageReference = ReferenceDocument & { data_base64?: string };
export async function extractDocument(file: File): Promise<ReferenceDocument> {
  if (
    ["image/png", "image/jpeg", "image/gif", "image/webp"].includes(file.type)
  ) {
    const bytes = new Uint8Array(await file.arrayBuffer());
    let binary = "";
    for (let i = 0; i < bytes.length; i += 8192)
      binary += String.fromCharCode(...bytes.subarray(i, i + 8192));
    return {
      name: file.name,
      media_type: file.type,
      text: "",
      data_base64: btoa(binary),
    } as ImageReference;
  }
  let text = "";
  let media_type = "text/plain";
  const append = (value: string) => {
    text += value;
  };
  if (/\.pdf$/i.test(file.name)) {
    media_type = "application/pdf";
    const pdfjs = await import("pdfjs-dist");
    pdfjs.GlobalWorkerOptions.workerSrc = new URL(
      "pdfjs-dist/build/pdf.worker.min.mjs",
      import.meta.url,
    ).href;
    const task = pdfjs.getDocument({
      data: await file.arrayBuffer(),
    });
    try {
      const pdf = await task.promise;
      for (let n = 1; n <= pdf.numPages; n++) {
        const page = await pdf.getPage(n);
        const content = await page.getTextContent();
        const pageText = content.items
          .map((item) => ("str" in item ? item.str : ""))
          .join(" ");
        if (pageText.trim()) append(`[Page ${n}]\n${pageText}\n`);
      }
    } finally {
      await task.destroy();
    }
  } else if (/\.xlsx$/i.test(file.name)) {
    media_type =
      "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet";
    const { default: ExcelJS } = await import("exceljs");
    const workbook = new ExcelJS.Workbook();
    await workbook.xlsx.load(await file.arrayBuffer());
    workbook.eachSheet((sheet) => {
      let started = false;
      sheet.eachRow((row) => {
        const cells: string[] = [];
        row.eachCell((cell) => {
          if (cell.text.trim()) cells.push(`${cell.address}: ${cell.text}`);
        });
        if (cells.length) {
          if (!started) {
            append(`[Sheet: ${sheet.name}]\n`);
            started = true;
          }
          append(`${cells.join("\t")}\n`);
        }
      });
    });
  } else if (/\.(txt|md|csv)$/i.test(file.name)) {
    append(await file.text());
  } else throw new Error("documentUnsupported");
  // A PDF without a text layer is kept; an Agent reads its pages as images.
  if (!text.trim() && media_type !== "application/pdf")
    throw new Error("documentEmpty");
  return { name: file.name, media_type, text };
}

export function AgentDocuments({
  documents,
  change,
  busyChange,
}: {
  documents: ReferenceDocument[];
  change: (documents: ReferenceDocument[]) => void;
  busyChange: (busy: boolean) => void;
}) {
  const { t } = useI18n();
  const [error, setError] = useState("");
  const [busy, setBusy] = useState(false);
  const sequence = useRef(0);
  return (
    <Group legend={t("agentDocuments")}>
      <Hint>{t("agentDocumentsHelp")}</Hint>
      <Field label={t("documentUpload")}>
        <Input
          type="file"
          accept=".pdf,.xlsx,.txt,.md,.csv,image/png,image/jpeg,image/gif,image/webp"
          multiple
          disabled={busy}
          onChange={async (event) => {
            const files = Array.from(event.target.files ?? []);
            event.target.value = "";
            const current = ++sequence.current;
            setBusy(true);
            busyChange(true);
            setError("");
            try {
              const next = [...documents];
              for (const file of files) next.push(await extractDocument(file));
              if (current === sequence.current) change(next);
            } catch (error) {
              setError(
                t(
                  error instanceof Error && error.message.startsWith("document")
                    ? error.message
                    : "documentReadError",
                ),
              );
            } finally {
              setBusy(false);
              busyChange(false);
            }
          }}
        />
      </Field>
      {busy && <Hint role="status">{t("documentReading")}</Hint>}
      {error && <Alert>{error}</Alert>}
      {documents.length > 0 && (
        <ul className="grid min-w-0 gap-2">
          {documents.map((document, index) => (
            <li
              key={`${index}-${document.name}`}
              className="flex min-w-0 items-start gap-2"
            >
              <Disclosure summary={document.name} className="min-w-0 flex-1">
                {document.media_type.startsWith("image/") ? (
                  <Hint>{document.media_type}</Hint>
                ) : (
                  <Pre>{document.text}</Pre>
                )}
              </Disclosure>
              <Button
                variant="ghost"
                size="sm"
                type="button"
                disabled={busy}
                onClick={() => change(documents.filter((_, i) => i !== index))}
              >
                {t("remove")} · {document.name}
              </Button>
            </li>
          ))}
        </ul>
      )}
    </Group>
  );
}
