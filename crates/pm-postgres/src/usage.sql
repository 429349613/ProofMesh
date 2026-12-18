-- One row per member, scoped to a single task. The running total on an
-- exploration order already includes its events and must not be added again.
WITH sessions AS (
    SELECT s.member_key AS member, count(*) AS sessions,
           sum(s.active_seconds) AS seconds, sum(s.verify_calls) AS calls,
           sum(s.reported_total_tokens) AS tokens,
           count(DISTINCT (s.node_id,s.node_version)) FILTER (
               WHERE s.saved_checkpoint<>0 AND n.version=s.node_version
               AND n.status IN ('VERIFIED','DECOMPOSED')
               AND trim(split_part(n.contributor,':',1))<>s.member_key
           ) AS handoffs,
           count(DISTINCT (s.node_id,s.node_version)) FILTER (
               WHERE s.outcome='FAILED_FALSE' AND n.status<>'PRUNED' AND n.version>s.node_version
           ) AS triggers
    FROM contribution_sessions s JOIN nodes n USING(node_id,task_id)
    WHERE s.task_id=$1 GROUP BY s.member_key
), research AS (
    SELECT trim(split_part(e.operator,':',1)) AS member, count(*) AS events, sum(e.tokens_used) AS tokens
    FROM exploration_events e JOIN explorations w USING(work_id)
    WHERE w.task_id=$1 AND e.kind IN ('claimed','candidate','draft_check','lean_verified',
          'conjecture','observation','question','checkpoint','blocked','complete','handoff')
    GROUP BY 1
)
SELECT member, COALESCE(s.sessions,0) AS sessions, COALESCE(s.seconds,0) AS seconds,
       COALESCE(s.calls,0) AS calls, COALESCE(s.handoffs,0) AS handoffs, COALESCE(s.triggers,0) AS triggers,
       COALESCE(r.events,0) AS events, COALESCE(r.tokens,0)::text AS research_tokens,
       (COALESCE(s.tokens,0)+COALESCE(r.tokens,0))::text AS tokens
FROM sessions s FULL OUTER JOIN research r USING(member)
