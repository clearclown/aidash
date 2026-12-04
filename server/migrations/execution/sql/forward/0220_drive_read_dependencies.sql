ALTER TABLE public.drive_read_dependencies ENABLE ROW LEVEL SECURITY;
ALTER TABLE public.drive_read_dependencies FORCE ROW LEVEL SECURITY;
CREATE POLICY tenant_isolation ON public.drive_read_dependencies AS PERMISSIVE FOR ALL TO PUBLIC
    USING ((SELECT public.aidash_deployment_scope()) OR tenant = (SELECT public.aidash_scope_tenant()))
    WITH CHECK ((SELECT public.aidash_deployment_scope()) OR tenant = (SELECT public.aidash_scope_tenant()));
ALTER TABLE public.drive_snapshot_pins ENABLE ROW LEVEL SECURITY;
ALTER TABLE public.drive_snapshot_pins FORCE ROW LEVEL SECURITY;
CREATE POLICY tenant_isolation ON public.drive_snapshot_pins AS PERMISSIVE FOR ALL TO PUBLIC
    USING ((SELECT public.aidash_deployment_scope()) OR tenant = (SELECT public.aidash_scope_tenant()))
    WITH CHECK ((SELECT public.aidash_deployment_scope()) OR tenant = (SELECT public.aidash_scope_tenant()));
ALTER TABLE public.drive_csv_keys ENABLE ROW LEVEL SECURITY;
ALTER TABLE public.drive_csv_keys FORCE ROW LEVEL SECURITY;
CREATE POLICY tenant_isolation ON public.drive_csv_keys AS PERMISSIVE FOR ALL TO PUBLIC
    USING ((SELECT public.aidash_deployment_scope()) OR tenant = (SELECT public.aidash_scope_tenant()))
    WITH CHECK ((SELECT public.aidash_deployment_scope()) OR tenant = (SELECT public.aidash_scope_tenant()));
