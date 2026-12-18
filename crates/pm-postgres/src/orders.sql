-- Bound the working set before looking up historical events. Only drafts in
-- the current epoch can prevent a timed-out order from reopening.
WITH page AS (
    SELECT w.work_id,w.node_id,w.version,w.status,w.epoch,w.direction,w.operator,w.agent,
           w.planner_agent,w.delegated_by,w.minutes,w.tokens_used,w.expires_at,w.task_id,
           CASE WHEN w.operations <> '[]' THEN w.created_at + 60.0*w.minutes END AS grant_end,
           n.version<>w.version OR n.status IN ('VERIFIED','PRUNED')
             OR NOT (t.status='ACTIVE' OR (t.status='GOLDBACH_STANDBY'
                 AND NOT (w.planner_agent='goldbach-gateway:auto' AND w.delegated_by<>'goldbach-gateway')
                 AND NOT EXISTS (SELECT FROM exploration_events x WHERE x.work_id=w.work_id AND x.kind='goldbach_issued')
             )) AS stale, extract(epoch FROM transaction_timestamp()) AS stamp
    FROM explorations w JOIN nodes n ON n.node_id=w.node_id AND n.task_id=w.task_id
    JOIN tasks t ON t.task_id=w.task_id
    WHERE w.task_id=$1 AND w.work_id>$2 AND ($3::bigint IS NULL OR w.work_id=$3)
    ORDER BY w.work_id LIMIT $4
)
SELECT w.work_id,w.node_id,w.version,w.direction,w.operator,w.agent,w.delegated_by,
       w.planner_agent,w.minutes,w.tokens_used,
       CASE
           WHEN w.status NOT IN ('OPEN','LEASED','CANDIDATE','BUDGET_EXHAUSTED') THEN w.status
           WHEN w.stale THEN 'SUPERSEDED'
           WHEN draft.event_id IS NOT NULL THEN
               CASE WHEN EXISTS (
                       SELECT FROM pm_json_each(draft.candidate,'$.ancestor_versions') frozen
                       LEFT JOIN nodes a ON a.node_id=frozen.key AND a.task_id=w.task_id
                       WHERE a.version::text IS DISTINCT FROM frozen.value OR a.status IN ('VERIFIED','PRUNED')
                    ) OR EXISTS (
                       SELECT FROM nodes c WHERE c.task_id=w.task_id AND c.status<>'PRUNED'
                       AND c.parent_node_id=pm_json_text(draft.candidate,'$.target_node_id')
                       AND NOT EXISTS (SELECT FROM pm_json_each(draft.candidate,'$.keep_children') k WHERE k.value=c.node_id)
                    ) THEN 'SUPERSEDED'
                    WHEN w.status='LEASED' AND (w.expires_at IS NULL OR LEAST(w.expires_at,w.grant_end)>w.stamp) THEN 'LEASED'
                    ELSE 'CANDIDATE' END
           WHEN w.status<>'CANDIDATE' AND w.grant_end<=w.stamp THEN 'GRANT_EXPIRED'
           WHEN w.status='BUDGET_EXHAUSTED' OR (w.status='LEASED' AND w.expires_at<=w.stamp) THEN 'OPEN'
           ELSE w.status END AS status
FROM page w
LEFT JOIN LATERAL (
    SELECT e.event_id,e.epoch,e.candidate FROM exploration_events e
    WHERE e.work_id=w.work_id AND e.kind='candidate' ORDER BY event_id DESC LIMIT 1
) draft ON w.epoch>0 AND draft.epoch=w.epoch AND NOT EXISTS (
    SELECT FROM exploration_events r WHERE r.work_id=w.work_id AND r.source_event=draft.event_id
      AND r.kind IN ('candidate_returned','candidate_rejected','adopted')
)
ORDER BY w.work_id
