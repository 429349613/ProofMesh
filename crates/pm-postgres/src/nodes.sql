SELECT n.node_id, n.parent_node_id, n.statement, n.imports, n.depends_on, n.version,
       n.dispatch_paused, NULLIF(n.pause_reason,'') AS pause_reason,
       NULLIF(n.pause_category,'') AS pause_category, NULLIF(n.planner_guidance,'') AS planner_guidance,
       n.difficulty, n.min_tier, n.preferred_tier, n.claimed_by, n.contributor, n.model_id,
       n.model_family, n.harness, n.lease_expires_at,
       CASE WHEN n.status='LEASED' AND n.lease_expires_at <= extract(epoch FROM transaction_timestamp())
            THEN 'OPEN' ELSE n.status END AS status,
       COALESCE((
           SELECT jsonb_agg(jsonb_build_object(
               'failure_id', f.id, 'disposition', f.doc->>'disposition',
               'instance', COALESCE(f.doc->>'instance',''),
               'lhs_lower_bound', COALESCE(f.doc->>'lhs_lower_bound',''),
               'rhs_upper_bound', COALESCE(f.doc->>'rhs_upper_bound',''),
               'reproduction', COALESCE(f.doc->>'reproduction',''),
               'reviewed_by', f.doc->>'reviewed_by', 'review_note', f.doc->>'review_note'
           ) ORDER BY f.id DESC)
           FROM (
               SELECT id, count_counterexample::jsonb AS doc FROM negative_cache
               WHERE node_id=n.node_id AND version=n.version AND count_counterexample IS NOT NULL
           ) f
           WHERE f.doc->>'disposition' IS NOT NULL
       ), '[]'::jsonb)::text AS evidence
FROM nodes n
WHERE n.task_id=$1
ORDER BY n.seq
