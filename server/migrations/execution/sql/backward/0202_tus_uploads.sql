DROP POLICY tenant_isolation ON public.core_tus_upload_parts;
ALTER TABLE public.core_tus_upload_parts NO FORCE ROW LEVEL SECURITY;
ALTER TABLE public.core_tus_upload_parts DISABLE ROW LEVEL SECURITY;
DROP POLICY tenant_isolation ON public.core_tus_uploads;
ALTER TABLE public.core_tus_uploads NO FORCE ROW LEVEL SECURITY;
ALTER TABLE public.core_tus_uploads DISABLE ROW LEVEL SECURITY;
