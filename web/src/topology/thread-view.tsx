import { useQuery } from "@tanstack/react-query";
import { useI18n } from "../ui";
import { transportGeneration } from "../transport";
import { readTopology } from "./api";
import { TopologyFrame } from "./picture";
export function ThreadTopology({
  id,
  exchange,
}: {
  id: string;
  exchange: () => void;
}) {
  const { t } = useI18n();
  const live = useQuery({
    queryKey: ["thread-topology", transportGeneration(), id],
    queryFn: ({ signal }) => readTopology(id, signal),
    retry: false,
    refetchInterval: 2000,
  });
  if (live.isError) return <p role="alert">{live.error.message}</p>;
  if (!live.data) return <p role="status">{t("loading")}</p>;
  return (
    <section className="space-y-3 p-3">
      <TopologyFrame snapshot={live.data} exchange={exchange} />
    </section>
  );
}
