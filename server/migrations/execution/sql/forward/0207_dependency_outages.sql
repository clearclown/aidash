ALTER TABLE public.dependency_outages ENABLE ROW LEVEL SECURITY;
ALTER TABLE public.dependency_outages FORCE ROW LEVEL SECURITY;
CREATE POLICY tenant_isolation ON public.dependency_outages AS PERMISSIVE FOR ALL TO PUBLIC
    USING ((SELECT public.aidash_deployment_scope()) OR tenant = (SELECT public.aidash_scope_tenant()))
    WITH CHECK ((SELECT public.aidash_deployment_scope()) OR tenant = (SELECT public.aidash_scope_tenant()));
