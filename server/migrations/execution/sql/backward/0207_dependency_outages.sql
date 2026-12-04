DROP POLICY tenant_isolation ON public.dependency_outages;
ALTER TABLE public.dependency_outages NO FORCE ROW LEVEL SECURITY;
ALTER TABLE public.dependency_outages DISABLE ROW LEVEL SECURITY;
