-- PostgreSQL validation function DDL has no typed Reinhardt operation.
-- Admits the Agent Browser's built-in tools (core.browser@1, ADR 0163) by checking
-- each against the stdio group's Sandboxed descriptor.
DO $$
DECLARE original text; copied text;
BEGIN
 IF to_regprocedure('public.aidash_descriptor_is_valid_before_browser_0095(jsonb)') IS NOT NULL THEN
  RAISE EXCEPTION 'browser tool contract backup already exists';
 END IF;
 original := pg_get_functiondef('public.aidash_descriptor_is_valid(jsonb)'::regprocedure);
 copied := replace(original, 'FUNCTION public.aidash_descriptor_is_valid(', 'FUNCTION public.aidash_descriptor_is_valid_before_browser_0095(');
 IF copied = original THEN RAISE EXCEPTION 'descriptor contract header missing'; END IF;
 EXECUTE copied;
END $$;

CREATE OR REPLACE FUNCTION public.aidash_descriptor_is_valid(value jsonb) RETURNS boolean
LANGUAGE plpgsql IMMUTABLE STRICT AS $$
BEGIN
 IF value->>'provider' IS DISTINCT FROM 'core.browser@1' THEN RETURN public.aidash_descriptor_is_valid_before_browser_0095(value); END IF;
 IF value->>'operation' IS NULL OR value->>'operation' NOT IN ('browser_navigate','browser_navigate_back','browser_snapshot','browser_click','browser_type','browser_fill_form','browser_press_key','browser_select_option','browser_hover','browser_drag','browser_file_upload','browser_handle_dialog','browser_wait_for','browser_tabs','browser_take_screenshot','browser_close','browser_handover')
  OR value->>'default_alias' IS DISTINCT FROM value->>'operation' THEN RETURN false; END IF;
 RETURN public.aidash_descriptor_is_valid_before_browser_0095(value || jsonb_build_object(
  'provider', 'core.mcp_stdio@1',
  'operation', 'mcp_stdio',
  'default_alias', 'mcp_stdio'));
EXCEPTION WHEN OTHERS THEN RETURN false;
END $$;
