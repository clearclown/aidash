import { useState } from "react";
import { useI18n } from "../ui";
import {
  memberKind,
  type Topology,
  type Member,
  type Pair,
  type Wake,
} from "./document";
const inputStyle = "w-full rounded border bg-surface px-2 py-1 text-sm";
const split = (value: string) =>
  value
    .split(",")
    .map((v) => v.trim())
    .filter(Boolean);
function TextField({
  label,
  value,
  save,
}: {
  label: string;
  value: string;
  save: (value: string) => void;
}) {
  // Commit a complete field on blur, allowing commas and incomplete references while typing.
  return (
    <label>
      {label}
      <input
        key={value}
        className={inputStyle}
        defaultValue={value}
        onBlur={(e) => {
          if (e.target.value !== value) save(e.target.value);
        }}
      />
    </label>
  );
}
function Traffic({
  kind,
  pairs,
  ids,
  change,
}: {
  kind: "ask" | "pass";
  pairs: Pair[];
  ids: string[];
  change: (pairs: Pair[]) => void;
}) {
  const { t } = useI18n();
  const [from, setFrom] = useState(""),
    [to, setTo] = useState("");
  const options = ids.map((id) => <option key={id}>{id}</option>);
  return (
    <fieldset className="space-y-1">
      <legend>{kind}</legend>
      {pairs.map(([a, b], i) => (
        <div key={i}>
          {a} → {b}{" "}
          <button
            type="button"
            onClick={() => change(pairs.filter((_, j) => j !== i))}
          >
            {t("remove")}
          </button>
        </div>
      ))}
      <div className="flex gap-1">
        <select
          aria-label={kind + " · " + t("topFrom")}
          value={from}
          onChange={(e) => setFrom(e.target.value)}
        >
          <option value="">{t("topFrom")}</option>
          {options}
        </select>
        →
        <select
          aria-label={kind + " · " + t("topTo")}
          value={to}
          onChange={(e) => setTo(e.target.value)}
        >
          <option value="">{t("topTo")}</option>
          {options}
        </select>
        <button
          type="button"
          disabled={
            !ids.includes(from) ||
            !ids.includes(to) ||
            pairs.some(([a, b]) => a === from && b === to)
          }
          onClick={() => change([...pairs, [from, to]])}
        >
          {t("add")}
        </button>
      </div>
    </fieldset>
  );
}
function Names({
  label,
  values,
  ids,
  change,
}: {
  label: string;
  values: string[];
  ids: string[];
  change: (v: string[]) => void;
}) {
  return (
    <fieldset>
      <legend>{label}</legend>
      <div className="flex flex-wrap gap-2">
        {ids.map((id) => (
          <label key={id}>
            <input
              type="checkbox"
              checked={values.includes(id)}
              onChange={(e) =>
                change(
                  e.target.checked
                    ? [...values, id]
                    : values.filter((v) => v !== id),
                )
              }
            />{" "}
            {id}
          </label>
        ))}
      </div>
    </fieldset>
  );
}
export function StructureFields({
  doc: source,
  change,
}: {
  doc: Topology;
  change: (doc: Topology) => void;
}) {
  const { t } = useI18n();
  const [unit, choose] = useState(""),
    [newId, setId] = useState("");
  const doc = structuredClone(source);
  const p = doc.participants.find((el) => "p/" + el.id === unit),
    l = doc.threads.find((el) => "t/" + el.id === unit);
  const ids = doc.participants.map((el) => el.id);
  const available =
    !!newId.trim() &&
    !ids.includes(newId.trim()) &&
    !doc.threads.some((el) => el.id === newId.trim());
  const save = () => change({ ...doc });
  const select = (group: "p" | "t") => {
    const id = newId.trim();
    if (!available) return;
    if (group === "p")
      doc.participants.push({ id, agent: "", role: "", tools: [], why: "" });
    else
      doc.threads.push({
        id,
        participants: [],
        writers: [],
        ask: [],
        pass: [],
        why: "",
      });
    setId("");
    choose(group + "/" + id);
    save();
  };
  const replace = (kind: string) => {
    if (!p) return;
    const { id, role, why, model, tools, secrets } = p;
    const reference =
      kind === "draft"
        ? { draft: { policy: "", instructions: "" } }
        : { [kind]: "" };
    doc.participants[doc.participants.indexOf(p)] = {
      id,
      role,
      why,
      model,
      tools,
      secrets,
      ...reference,
    } as Member;
    save();
  };
  return (
    <details className="rounded border p-2">
      <summary>{t("topStructure")}</summary>
      <div className="grid gap-2 py-2">
        <label>
          {t("topUnit")}
          <select
            className={inputStyle}
            value={unit}
            onChange={(e) => choose(e.target.value)}
          >
            <option value="">{t("topPoints")}</option>
            {doc.participants.map((el) => (
              <option key={"p/" + el.id} value={"p/" + el.id}>
                {t(memberKind(el))} · {el.id}
              </option>
            ))}
            {doc.threads.map((el) => (
              <option key={"t/" + el.id} value={"t/" + el.id}>
                Thread · {el.id}
              </option>
            ))}
          </select>
        </label>
        {p && (
          <>
            <label>
              {t("kind")}
              <select
                className={inputStyle}
                value={memberKind(p)}
                onChange={(e) => replace(e.target.value)}
              >
                {["agent", "draft", "person", "node"].map((k) => (
                  <option value={k} key={k}>
                    {t(k)}
                  </option>
                ))}
              </select>
            </label>
            {"draft" in p ? (
              <>
                {(["policy", "instructions"] as const).map((k) => (
                  <TextField
                    key={k}
                    label={t(k)}
                    value={p.draft[k]}
                    save={(v) => {
                      p.draft[k] = v;
                      save();
                    }}
                  />
                ))}
              </>
            ) : (
              <TextField
                label={t("reference")}
                value={
                  "agent" in p ? p.agent : "person" in p ? p.person : p.node
                }
                save={(v) => {
                  if ("agent" in p) p.agent = v;
                  else if ("person" in p) p.person = v;
                  else p.node = v;
                  save();
                }}
              />
            )}
            <TextField
              label={t("topRole")}
              value={p.role}
              save={(v) => {
                p.role = v;
                save();
              }}
            />
            <TextField
              label={t("model")}
              value={p.model ?? ""}
              save={(v) => {
                if (v) p.model = v;
                else delete p.model;
                save();
              }}
            />
            <TextField
              label={t("tools")}
              value={p.tools?.join(", ") ?? ""}
              save={(v) => {
                p.tools = split(v);
                save();
              }}
            />
          </>
        )}
        {l && (
          <>
            <Names
              label={t("topMembers")}
              values={l.participants}
              ids={ids}
              change={(v) => {
                l.participants = v;
                save();
              }}
            />
            <Names
              label={t("topWriters")}
              values={l.writers}
              ids={l.participants}
              change={(v) => {
                l.writers = v;
                save();
              }}
            />
            {(["ask", "pass"] as const).map((kind) => (
              <Traffic
                key={l.id + kind}
                kind={kind}
                pairs={l[kind]}
                ids={l.participants}
                change={(v) => {
                  l[kind] = v;
                  save();
                }}
              />
            ))}
            <label>
              {t("topWake")}
              <select
                className={inputStyle}
                value={
                  typeof l.wake === "object" ? "moderator" : (l.wake ?? "")
                }
                onChange={(e) => {
                  const v = e.target.value;
                  if (!v) delete l.wake;
                  else
                    l.wake =
                      v === "moderator"
                        ? { moderator: l.writers[0] ?? "" }
                        : (v as Wake);
                  save();
                }}
              >
                <option value="">—</option>
                {["named", "all", "moderator"].map((v) => (
                  <option key={v}>{v}</option>
                ))}
              </select>
            </label>
            {typeof l.wake === "object" && (
              <TextField
                label={t("topModerator")}
                value={l.wake.moderator}
                save={(v) => {
                  l.wake = { moderator: v };
                  save();
                }}
              />
            )}
          </>
        )}
        {p || l ? (
          <>
            <TextField
              label={t("topWhy")}
              value={(p ?? l)!.why}
              save={(v) => {
                (p ?? l)!.why = v;
                save();
              }}
            />
            <button
              type="button"
              className="justify-self-start underline"
              onClick={() => {
                if (p)
                  doc.participants = doc.participants.filter((el) => el !== p);
                else doc.threads = doc.threads.filter((el) => el !== l);
                choose("");
                save();
              }}
            >
              {t("remove")}
            </button>
          </>
        ) : (
          <>
            <Names
              label={t("topEntry")}
              values={doc.entry_points}
              ids={ids}
              change={(v) => {
                doc.entry_points = v;
                save();
              }}
            />
            <Names
              label={t("topExit")}
              values={doc.exit_points}
              ids={ids}
              change={(v) => {
                doc.exit_points = v;
                save();
              }}
            />
            <TextField
              label={t("topWhy")}
              value={doc.why_entry_exit}
              save={(v) => {
                doc.why_entry_exit = v;
                save();
              }}
            />
          </>
        )}
        <label>
          {t("topNewId")}
          <input
            className={inputStyle}
            value={newId}
            onChange={(e) => setId(e.target.value)}
          />
        </label>
        <div className="flex gap-2">
          <button
            type="button"
            disabled={!available}
            onClick={() => select("p")}
          >
            {t("topAddMember")}
          </button>
          <button
            type="button"
            disabled={!available}
            onClick={() => select("t")}
          >
            {t("topAddThread")}
          </button>
        </div>
      </div>
    </details>
  );
}
