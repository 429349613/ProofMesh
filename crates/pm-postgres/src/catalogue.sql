-- One snapshot for all tasks. Shared children and ordinary children both
-- prevent a node from being counted as a leaf. Expired leases are projected,
-- never reclaimed by this read.
WITH active AS (
    SELECT task_id, node_id, parent_node_id, dispatch_paused, imports, depends_on,
        CASE WHEN status = 'LEASED' AND lease_expires_at <= extract(epoch FROM statement_timestamp())
             THEN 'OPEN' ELSE status END AS status
    FROM nodes WHERE status <> 'PRUNED'
), parents AS (
    SELECT task_id, parent_node_id FROM active WHERE parent_node_id IS NOT NULL
    UNION
    SELECT e.task_id, e.parent_id FROM node_edges e
    JOIN active c ON c.task_id = e.task_id AND c.node_id = e.child_id
), leaves AS (
    SELECT a.*, p.parent_node_id IS NULL AS leaf
    FROM active a LEFT JOIN parents p ON p.task_id=a.task_id AND p.parent_node_id=a.node_id
), activity AS (
    SELECT task_id, max(at) AS latest FROM (
        SELECT task_id, created_at AS at FROM task_notes
        UNION ALL SELECT task_id, last_activity_at FROM contribution_sessions
        UNION ALL SELECT n.task_id, d.created_at FROM dispatch_events d JOIN nodes n USING(node_id)
        UNION ALL SELECT task_id, created_at FROM replan_proposals
        UNION ALL SELECT n.task_id, a.updated_at FROM submission_attempts a JOIN nodes n USING(node_id)
    ) events GROUP BY task_id
)
SELECT t.task_id, t.module_name, t.status, t.backend, t.owner_planner, t.co_planners,
    t.priority, t.tags, t.dispatch_enabled,
    count(*) FILTER (WHERE n.status='LEASED') AS leased_nodes,
    count(*) FILTER (WHERE n.status='VERIFIED' AND n.leaf) AS verified_leaves,
    count(*) FILTER (WHERE n.leaf) AS total_leaves,
    count(*) FILTER (WHERE n.status='NEEDS_REPLAN') AS needs_replan_nodes,
    count(*) FILTER (WHERE n.dispatch_paused=1 AND n.status IN ('OPEN','LEASED','NEEDS_REPLAN')) AS paused_count,
    (SELECT count(*) FROM replan_proposals r WHERE r.task_id=t.task_id AND r.status='PENDING') AS pending_replan_proposals,
    a.latest AS recent_activity_at,
    -- Only send dependency results and import names, not entire proof trees.
    COALESCE(jsonb_agg(jsonb_build_array(
        NOT EXISTS (
            SELECT FROM jsonb_array_elements_text(n.depends_on::jsonb) dep(id)
            LEFT JOIN nodes d ON d.task_id=t.task_id AND d.node_id=dep.id
            WHERE d.status IS NULL OR d.status NOT IN ('VERIFIED','DECOMPOSED')
        ),
        n.imports::jsonb || COALESCE((
            SELECT jsonb_agg(module) FROM jsonb_array_elements_text(n.depends_on::jsonb) dep(id)
            JOIN nodes d ON d.task_id=t.task_id AND d.node_id=dep.id AND d.status <> 'PRUNED'
            CROSS JOIN LATERAL jsonb_array_elements_text(d.imports::jsonb) item(module)
        ), '[]'::jsonb)
    )) FILTER (WHERE n.leaf AND n.status='OPEN' AND n.dispatch_paused=0
                  AND t.status='ACTIVE' AND t.dispatch_enabled=1
                  AND NOT (t.tags::jsonb ? 'goldbach:catalogue-paused')), '[]'::jsonb)::text AS candidates
FROM tasks t LEFT JOIN leaves n USING(task_id) LEFT JOIN activity a USING(task_id)
WHERE $1::text IS NULL OR t.owner_planner=$1 OR t.co_planners::jsonb ? $1
GROUP BY t.task_id, a.latest
ORDER BY t.task_id
