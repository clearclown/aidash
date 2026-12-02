ALTER TABLE public.agent_knowledge_texts ENABLE ROW LEVEL SECURITY;
ALTER TABLE public.agent_knowledge_texts FORCE ROW LEVEL SECURITY;
CREATE POLICY tenant_isolation ON public.agent_knowledge_texts AS PERMISSIVE FOR ALL TO PUBLIC
    USING ((SELECT public.aidash_deployment_scope()) OR tenant = (SELECT public.aidash_scope_tenant()))
    WITH CHECK ((SELECT public.aidash_deployment_scope()) OR tenant = (SELECT public.aidash_scope_tenant()));
ALTER TABLE public.agent_knowledge_extractions ENABLE ROW LEVEL SECURITY;
ALTER TABLE public.agent_knowledge_extractions FORCE ROW LEVEL SECURITY;
CREATE POLICY tenant_isolation ON public.agent_knowledge_extractions AS PERMISSIVE FOR ALL TO PUBLIC
    USING ((SELECT public.aidash_deployment_scope()) OR tenant = (SELECT public.aidash_scope_tenant()))
    WITH CHECK ((SELECT public.aidash_deployment_scope()) OR tenant = (SELECT public.aidash_scope_tenant()));
