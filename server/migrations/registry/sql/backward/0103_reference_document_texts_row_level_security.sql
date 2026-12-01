DROP POLICY tenant_isolation ON public.agent_knowledge_extractions;
ALTER TABLE public.agent_knowledge_extractions NO FORCE ROW LEVEL SECURITY;
ALTER TABLE public.agent_knowledge_extractions DISABLE ROW LEVEL SECURITY;
DROP POLICY tenant_isolation ON public.agent_knowledge_texts;
ALTER TABLE public.agent_knowledge_texts NO FORCE ROW LEVEL SECURITY;
ALTER TABLE public.agent_knowledge_texts DISABLE ROW LEVEL SECURITY;
