DROP POLICY tenant_isolation ON public.drive_index_files;
ALTER TABLE public.drive_index_files NO FORCE ROW LEVEL SECURITY;
ALTER TABLE public.drive_index_files DISABLE ROW LEVEL SECURITY;
