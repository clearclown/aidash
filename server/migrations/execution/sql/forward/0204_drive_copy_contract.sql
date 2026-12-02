-- PostgreSQL validation function bodies require SQL DDL.
DO $$
DECLARE original text; copied text;
BEGIN
 original := pg_get_functiondef('public.aidash_descriptor_is_valid(jsonb)'::regprocedure);
 copied := replace(original, 'FUNCTION public.aidash_descriptor_is_valid(', 'FUNCTION public.aidash_descriptor_before_drive_copy_0187(');
 IF copied = original THEN RAISE EXCEPTION 'descriptor contract header missing'; END IF;
 EXECUTE copied;
 original := pg_get_functiondef('public.aidash_agent_bindings_is_valid(jsonb)'::regprocedure);
 copied := replace(original, 'FUNCTION public.aidash_agent_bindings_is_valid(', 'FUNCTION public.aidash_agent_before_drive_copy_0187(');
 IF copied = original THEN RAISE EXCEPTION 'Agent contract header missing'; END IF;
 EXECUTE copied;
END $$;

-- drive_copy writes one file into the Run's Scratch Space, as attachment_copy does.
CREATE OR REPLACE FUNCTION public.aidash_descriptor_is_valid(value jsonb) RETURNS boolean
LANGUAGE plpgsql IMMUTABLE STRICT AS $$
BEGIN
 IF value->>'provider' IS DISTINCT FROM 'core.drives@1' OR value->>'operation' IS DISTINCT FROM 'drive_copy' THEN
  RETURN public.aidash_descriptor_before_drive_copy_0187(value);
 END IF;
 IF value->>'default_alias' IS DISTINCT FROM 'drive_copy' THEN
  RETURN false;
 END IF;
 RETURN public.aidash_descriptor_before_drive_copy_0187(value || jsonb_build_object(
  'provider', 'core.files@1', 'operation', 'attachment_copy', 'default_alias', 'attachment_copy'));
EXCEPTION WHEN OTHERS THEN RETURN false;
END $$;

CREATE OR REPLACE FUNCTION public.aidash_agent_bindings_is_valid(value jsonb) RETURNS boolean
LANGUAGE plpgsql IMMUTABLE STRICT AS $$
DECLARE removals jsonb;
BEGIN
 removals := value->'remove_default';
 IF jsonb_typeof(removals) = 'array' AND removals ? 'drive_copy' THEN
  IF (SELECT count(*) FROM jsonb_array_elements(removals) item WHERE item = '"drive_copy"'::jsonb) > 1 THEN
   RETURN false;
  END IF;
  -- Recognize the extra default without collapsing it into another default.
  value := jsonb_set(value, '{remove_default}', removals - 'drive_copy');
 END IF;
 RETURN public.aidash_agent_before_drive_copy_0187(value);
EXCEPTION WHEN OTHERS THEN RETURN false;
END $$;
