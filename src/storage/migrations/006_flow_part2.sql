-- Migration 006: Request Flow Builder Part 2 extensions
-- Stores schemas, setup/teardown steps, datasets, and iteration settings on flows,
-- plus trigger_type, iteration_label, and performance/schema failure counts on flow_runs.

ALTER TABLE flows ADD COLUMN part2_json TEXT NOT NULL DEFAULT '{}';

ALTER TABLE flow_runs ADD COLUMN trigger_type TEXT NOT NULL DEFAULT 'manual';
ALTER TABLE flow_runs ADD COLUMN iteration_label TEXT;
ALTER TABLE flow_runs ADD COLUMN performance_failures INTEGER NOT NULL DEFAULT 0;
ALTER TABLE flow_runs ADD COLUMN schema_failures INTEGER NOT NULL DEFAULT 0;
