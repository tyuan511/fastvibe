UPDATE view_events AS v
SET payload = json_set(v.payload, '$.change.Message.phase', s.phase)
FROM saved_phases AS s
WHERE v.run_id = s.run_id AND v.payload ->> '$.change.Message.id' = s.item_id
  AND coalesce(v.payload ->> '$.scope.session_id', '') = s.owner
  AND coalesce(nullif(v.payload ->> '$.scope.agent_id', s.owner), '') = s.agent
  AND coalesce(v.payload ->> '$.scope.parent_tool_use_id', '') = s.parent;

UPDATE view_runs AS v
SET payload = json_set(v.payload, '$.messages', (
    SELECT json_group_array(json(CASE WHEN s.phase IS NULL THEN m.value
                                 ELSE json_set(m.value, '$.value.phase', s.phase) END)
                            ORDER BY cast(m.key AS INTEGER))
    FROM json_each(v.payload, '$.messages') AS m
    LEFT JOIN saved_phases AS s ON s.run_id = v.run_id AND s.item_id = m.value ->> '$.value.id'
        AND s.owner = coalesce(m.value ->> '$.scope.session_id', '')
        AND s.agent = coalesce(nullif(m.value ->> '$.scope.agent_id', s.owner), '')
        AND s.parent = coalesce(m.value ->> '$.scope.parent_tool_use_id', '')
))
WHERE v.run_id IN (SELECT run_id FROM saved_phases);

DROP TABLE saved_phases;
