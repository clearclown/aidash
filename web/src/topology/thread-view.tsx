import { SaveDraft } from "./saved";
import { useState } from "react";
import { ThreadEditor } from "./editor";
import { ThreadReplay } from "./replay";
import { useQuery } from "@tanstack/react-query";
import { useI18n } from "../ui";
import { transportGeneration } from "../transport";
import { readTopology } from "./api";
import { TopologyFrame } from "./picture";
export function ThreadTopology({
  id,
  exchange,
  canSave,
}: {
  id: string;
  exchange: () => void;
  canSave: boolean;
}) {
  const { t } = useI18n();
  const [replay, setReplay] = useState(false);
  const [editing, setEditing] = useState(false);
  const live = useQuery({
    queryKey: ["thread-topology", transportGeneration(), id],
    queryFn: ({ signal }) => readTopology(id, signal),
    retry: false,
    refetchInterval: replay ? false : 2000,
  });
  if (live.isError) return <p role="alert">{live.error.message}</p>;
  if (!live.data) return <p role="status">{t("loading")}</p>;
  return (
    <section className="space-y-3 p-3">
      <button
        className="rounded border px-2"
        onClick={() => setReplay(!replay)}
      >
        {t(replay ? "topLive" : "topReplay")}
      </button>
      {!replay && live.data.can_write && (
        <button
          className="rounded border px-2"
          onClick={() => setEditing(!editing)}
        >
          {t("topEdit")}
        </button>
      )}
      {editing && !replay && live.data.can_write && (
        <ThreadEditor
          id={id}
          snapshot={live.data}
          done={() => setEditing(false)}
        />
      )}
      {!replay && canSave && live.data.topology && (
        <SaveDraft id={id} revision={live.data.topology.revision} />
      )}
      {replay ? (
        <ThreadReplay id={id} exchange={exchange} />
      ) : (
        <TopologyFrame snapshot={live.data} exchange={exchange} />
      )}
    </section>
  );
}
