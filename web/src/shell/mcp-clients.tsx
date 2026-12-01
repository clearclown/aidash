import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { PlugZap } from "lucide-react";
import type { ReactNode } from "react";
import { apiFetch } from "../transport";
import { useI18n } from "../ui";

/** One MCP client the person allowed to act as them (#1207). */
export type AuthorizedMcpClient = {
  id: string;
  client_id: string;
  client_name: string;
  created_at: string;
  last_used_at: string;
  expires_at: string;
};

const key = ["mcp-clients"] as const;

const copy = {
  "en-US": {
    title: "MCP clients",
    none: "No MCP client can act as you.",
    revoke: "Revoke",
    lastUsed: "Last used",
    failed: "Could not revoke this client.",
  },
  "ja-JP": {
    title: "MCP クライアント",
    none: "あなたとして動ける MCP クライアントはありません。",
    revoke: "取り消す",
    lastUsed: "最終利用",
    failed: "このクライアントを取り消せませんでした。",
  },
} as const;

/**
 * The MCP clients, such as Claude Code or Codex, that the person signed in to
 * this Deployment's `/mcp`, each with a revoke action. Renders nothing when
 * the list cannot be read, for example in the Desktop app.
 */
export function McpClients({
  group,
}: {
  group: (label: string, children: ReactNode) => ReactNode;
}) {
  const { locale } = useI18n();
  const text = copy[locale];
  const queryClient = useQueryClient();
  const clients = useQuery({
    queryKey: key,
    queryFn: () => apiFetch<AuthorizedMcpClient[]>("/api/mcp-clients"),
    retry: false,
  });
  const revoke = useMutation({
    mutationFn: (id: string) =>
      apiFetch<void>(`/api/mcp-clients/${encodeURIComponent(id)}`, {
        method: "DELETE",
      }),
    onSuccess: () => void queryClient.invalidateQueries({ queryKey: key }),
  });
  if (!clients.data) return null;
  return group(
    text.title,
    <div className="grid gap-1" data-testid="mcp-clients">
      {clients.data.length === 0 && (
        <span className="text-muted-foreground">{text.none}</span>
      )}
      {clients.data.map((client) => (
        <div key={client.id} className="flex items-center gap-2">
          <span className="min-w-0 flex-1">
            <span className="block truncate" title={client.client_id}>
              {client.client_name}
            </span>
            <span className="block truncate text-[11px] text-faint">
              {text.lastUsed}{" "}
              {new Date(client.last_used_at).toLocaleString(locale)}
            </span>
          </span>
          <button
            type="button"
            disabled={revoke.isPending}
            onClick={() => revoke.mutate(client.id)}
            className="h-6 rounded-md px-2 text-xs text-muted-foreground transition-colors duration-150 hover:bg-accent hover:text-foreground"
          >
            {text.revoke}
          </button>
        </div>
      ))}
      {revoke.isError && <span role="alert">{text.failed}</span>}
    </div>,
  );
}

export const mcpClientsIcon = PlugZap;
