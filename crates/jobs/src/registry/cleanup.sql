CREATE TEMP TABLE assignments AS SELECT id, type, workflow_state, duplication_started_at, importing_started_at, updated_at FROM public.assignments WITH NO DATA;
INSERT INTO assignments
SELECT row_number() over (order by state, kind, age),kind,state,
 timestamp '2026-07-01' - age * interval '1 minute',timestamp '2026-07-01' - age * interval '1 minute',timestamp '2026-01-01'
FROM unnest(array['duplicating','migrating','importing','outcome_alignment_cloning']) state,
unnest(array['Assignment','SubAssignment',NULL]) kind, unnest(array[15,16,30,31]) age;
CREATE TEMP TABLE feature_flags AS SELECT id, feature, updated_at FROM public.feature_flags WITH NO DATA;
INSERT INTO feature_flags VALUES (1,'obsolete_test_flag','2026-05-01'), (2,'obsolete_test_flag','2026-05-02'), (3,'new_quizzes_report_failed_duplicates','2026-05-01');
