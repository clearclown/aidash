ALTER TABLE public.execution_space_base_versions ENABLE ROW LEVEL SECURITY;
ALTER TABLE public.execution_space_base_versions FORCE ROW LEVEL SECURITY;
CREATE POLICY tenant_isolation ON public.execution_space_base_versions AS PERMISSIVE FOR ALL TO PUBLIC
    USING ((SELECT public.aidash_deployment_scope()) OR tenant = (SELECT public.aidash_scope_tenant()))
    WITH CHECK ((SELECT public.aidash_deployment_scope()) OR tenant = (SELECT public.aidash_scope_tenant()));
ALTER TABLE public.execution_space_base_blobs ENABLE ROW LEVEL SECURITY;
ALTER TABLE public.execution_space_base_blobs FORCE ROW LEVEL SECURITY;
CREATE POLICY tenant_isolation ON public.execution_space_base_blobs AS PERMISSIVE FOR ALL TO PUBLIC
    USING ((SELECT public.aidash_deployment_scope()) OR tenant = (SELECT public.aidash_scope_tenant()))
    WITH CHECK ((SELECT public.aidash_deployment_scope()) OR tenant = (SELECT public.aidash_scope_tenant()));
ALTER TABLE public.execution_task_layers ENABLE ROW LEVEL SECURITY;
ALTER TABLE public.execution_task_layers FORCE ROW LEVEL SECURITY;
CREATE POLICY tenant_isolation ON public.execution_task_layers AS PERMISSIVE FOR ALL TO PUBLIC
    USING ((SELECT public.aidash_deployment_scope()) OR tenant = (SELECT public.aidash_scope_tenant()))
    WITH CHECK ((SELECT public.aidash_deployment_scope()) OR tenant = (SELECT public.aidash_scope_tenant()));
ALTER TABLE public.execution_task_pods ENABLE ROW LEVEL SECURITY;
ALTER TABLE public.execution_task_pods FORCE ROW LEVEL SECURITY;
CREATE POLICY tenant_isolation ON public.execution_task_pods AS PERMISSIVE FOR ALL TO PUBLIC
    USING ((SELECT public.aidash_deployment_scope()) OR tenant = (SELECT public.aidash_scope_tenant()))
    WITH CHECK ((SELECT public.aidash_deployment_scope()) OR tenant = (SELECT public.aidash_scope_tenant()));
ALTER TABLE public.execution_layer_checkpoints ENABLE ROW LEVEL SECURITY;
ALTER TABLE public.execution_layer_checkpoints FORCE ROW LEVEL SECURITY;
CREATE POLICY tenant_isolation ON public.execution_layer_checkpoints AS PERMISSIVE FOR ALL TO PUBLIC
    USING ((SELECT public.aidash_deployment_scope()) OR tenant = (SELECT public.aidash_scope_tenant()))
    WITH CHECK ((SELECT public.aidash_deployment_scope()) OR tenant = (SELECT public.aidash_scope_tenant()));
