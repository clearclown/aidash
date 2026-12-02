DROP POLICY tenant_isolation ON public.site_signins;
ALTER TABLE public.site_signins NO FORCE ROW LEVEL SECURITY;
ALTER TABLE public.site_signins DISABLE ROW LEVEL SECURITY;
