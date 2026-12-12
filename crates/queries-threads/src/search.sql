WITH owned AS (
  SELECT id FROM gatehouse_documents
  WHERE kind = 'sessions' AND NOT is_deleted AND body ->> 'owner_id' = $1
), messages AS (
  SELECT s.id AS session_id, 'user' AS source, d.id AS first_id,
         d.body -> 'message' ->> 'text' AS text
  FROM owned s JOIN gatehouse_documents d
    ON d.kind = 'session_messages' AND NOT d.is_deleted
    AND d.id >= s.id || '-' AND d.id < s.id || '.'
    AND d.body ->> 'session_id' = s.id
  UNION ALL
  SELECT s.id, 'assistant', min(d.id),
         string_agg(d.body -> 'event' ->> 'text', '' ORDER BY d.id)
  FROM owned s JOIN gatehouse_documents d
    ON d.kind = 'session_events' AND NOT d.is_deleted
    AND d.id >= s.id || '-' AND d.id < s.id || '.'
    AND d.body ->> 'session_id' = s.id AND d.body -> 'event' ->> 'type' = 'text_delta'
  GROUP BY s.id, d.body -> 'event' ->> 'turn_id'
), matched AS (
  SELECT session_id, source, first_id || '/' || source AS cursor, text,
         MATCH_POSITION AS position FROM messages
)
SELECT session_id, source, cursor,
       substr(text, CASE WHEN position > 40 THEN position - 40 ELSE 1 END, 160) AS snippet
FROM matched WHERE position > 0 AND cursor > $3
ORDER BY cursor LIMIT 21
