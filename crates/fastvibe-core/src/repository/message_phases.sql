-- An item ID is local to its conversation and run. A final turn snapshot
-- may be the only record that contains the item.
CREATE TEMP TABLE saved_phases (
    run_id TEXT, owner TEXT, agent TEXT, parent TEXT, item_id TEXT, phase TEXT,
    PRIMARY KEY (run_id, owner, agent, parent, item_id)
) WITHOUT ROWID;

INSERT OR REPLACE INTO saved_phases
SELECT e.run_id, coalesce(json_extract(e.payload, '$.Protocol.scope.session_id'), ''),
       '', '', item.value ->> '$.id', item.value ->> '$.phase'
FROM events e
JOIN json_each(
    CASE json_extract(e.payload, '$.Protocol.name')
        WHEN 'item/started' THEN json_array(e.payload -> '$.Protocol.payload.params.item')
        WHEN 'item/completed' THEN json_array(e.payload -> '$.Protocol.payload.params.item')
        WHEN 'turn/completed' THEN e.payload -> '$.Protocol.payload.params.turn.items'
    END
) AS item
WHERE item.type = 'object' AND item.value ->> '$.type' = 'agentMessage'
  AND typeof(item.value ->> '$.id') = 'text'
  AND item.value ->> '$.phase' IN ('commentary', 'partial_answer', 'final_answer')
ORDER BY e.seq;
