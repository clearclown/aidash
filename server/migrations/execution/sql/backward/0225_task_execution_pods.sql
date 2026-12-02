DROP POLICY tenant_isolation ON public.execution_space_base_versions;
ALTER TABLE public.execution_space_base_versions NO FORCE ROW LEVEL SECURITY;
ALTER TABLE public.execution_space_base_versions DISABLE ROW LEVEL SECURITY;

DROP POLICY tenant_isolation ON public.execution_space_base_blobs;
ALTER TABLE public.execution_space_base_blobs NO FORCE ROW LEVEL SECURITY;
ALTER TABLE public.execution_space_base_blobs DISABLE ROW LEVEL SECURITY;

DROP POLICY tenant_isolation ON public.execution_task_layers;
ALTER TABLE public.execution_task_layers NO FORCE ROW LEVEL SECURITY;
ALTER TABLE public.execution_task_layers DISABLE ROW LEVEL SECURITY;

DROP POLICY tenant_isolation ON public.execution_task_pods;
ALTER TABLE public.execution_task_pods NO FORCE ROW LEVEL SECURITY;
ALTER TABLE public.execution_task_pods DISABLE ROW LEVEL SECURITY;
