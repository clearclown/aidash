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
-- Stint endings include external pauses and lease transitions. Enqueue the
-- exact owning incarnation in the transaction that closes the Stint.
CREATE FUNCTION public.aidash_enqueue_layer_checkpoint() RETURNS trigger
LANGUAGE plpgsql AS $$
BEGIN
    INSERT INTO public.execution_layer_checkpoints
        (id,tenant,scratch_space_id,layer_id,pod_id,pod_generation,task_generation,ended_at,retry_at,state)
    SELECT NEW.id,p.tenant,p.scratch_space_id,l.id,p.id,p.generation,l.task_generation,NEW.ended_at,NEW.ended_at,CASE WHEN p.state = 'lost' THEN 'lost' ELSE 'pending' END
    FROM public.task_executions r
    JOIN public.execution_task_layers l ON l.tenant = r.tenant AND l.task_id = r.task_id
    JOIN public.execution_task_pods p ON p.layer_id = l.id
    WHERE r.id = NEW.run_id AND p.state IN ('running','provisioning','stopped','lost')
    ON CONFLICT (id) DO NOTHING;
    RETURN NULL;
END;
$$;
CREATE TRIGGER aidash_enqueue_layer_checkpoint AFTER UPDATE OF ended_at ON public.stints
    FOR EACH ROW WHEN (OLD.ended_at IS NULL AND NEW.ended_at IS NOT NULL)
    EXECUTE FUNCTION public.aidash_enqueue_layer_checkpoint();
