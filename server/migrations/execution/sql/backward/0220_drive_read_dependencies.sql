DROP POLICY tenant_isolation ON public.drive_csv_keys;
ALTER TABLE public.drive_csv_keys NO FORCE ROW LEVEL SECURITY;
ALTER TABLE public.drive_csv_keys DISABLE ROW LEVEL SECURITY;
DROP POLICY tenant_isolation ON public.drive_snapshot_pins;
ALTER TABLE public.drive_snapshot_pins NO FORCE ROW LEVEL SECURITY;
ALTER TABLE public.drive_snapshot_pins DISABLE ROW LEVEL SECURITY;
DROP POLICY tenant_isolation ON public.drive_read_dependencies;
ALTER TABLE public.drive_read_dependencies NO FORCE ROW LEVEL SECURITY;
ALTER TABLE public.drive_read_dependencies DISABLE ROW LEVEL SECURITY;
