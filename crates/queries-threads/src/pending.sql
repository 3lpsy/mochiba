SELECT m.body -> 'message' ->> 'turn_id' AS turn_id
FROM gatehouse_documents m
LEFT JOIN gatehouse_documents ack
  ON ack.kind = 'assignment_results' AND NOT ack.is_deleted
 AND ack.id = (m.body ->> 'machine_id') || substr(m.id, length(CAST($3 AS TEXT)) + 1)
WHERE m.kind = 'session_messages' AND NOT m.is_deleted
  AND m.id >= $1 AND m.id < $2 AND m.body ->> 'session_id' = $3
  AND (ack.id IS NULL OR CAST(ack.body AS TEXT) <> 'false')
EXCEPT
SELECT e.body -> 'event' ->> 'turn_id'
FROM gatehouse_documents e
WHERE e.kind = 'session_events' AND NOT e.is_deleted
  AND e.id >= $1 AND e.id < $2 AND e.body ->> 'session_id' = $3
  AND e.body -> 'event' ->> 'type' = 'turn_completed'
LIMIT 1
