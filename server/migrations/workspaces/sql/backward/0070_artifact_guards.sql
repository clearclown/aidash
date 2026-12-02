-- DropTable's reversal can add this ORM-only check. The original physical
-- artifacts_kind_check was restored by the typed reversal.
ALTER TABLE public.artifacts DROP CONSTRAINT IF EXISTS artifacts_kind_model_enum_check;
ALTER TABLE public.artifacts ENABLE ROW LEVEL SECURITY;
ALTER TABLE public.artifacts FORCE ROW LEVEL SECURITY;
CREATE POLICY tenant_isolation ON public.artifacts AS PERMISSIVE FOR ALL TO PUBLIC
    USING ((SELECT public.aidash_deployment_scope()) OR tenant = (SELECT public.aidash_scope_tenant()))
    WITH CHECK ((SELECT public.aidash_deployment_scope()) OR tenant = (SELECT public.aidash_scope_tenant()));
CREATE TRIGGER atomic_write_guard BEFORE INSERT OR DELETE OR UPDATE OR TRUNCATE ON public.artifacts
    FOR EACH STATEMENT EXECUTE FUNCTION public.atomic_write_guard();
CREATE FUNCTION public.aidash_release_artifact_retention() RETURNS trigger
    LANGUAGE plpgsql AS $$
BEGIN
    DELETE FROM public.core_retention_holds
     WHERE holder_kind = 'artifact'
       AND holder_id = OLD.id::text
       AND tenant = OLD.tenant;
    RETURN OLD;
END;
$$;
CREATE TRIGGER artifacts_release_retention AFTER DELETE ON public.artifacts
    FOR EACH ROW EXECUTE FUNCTION public.aidash_release_artifact_retention();
