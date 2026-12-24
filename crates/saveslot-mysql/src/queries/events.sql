SELECT event_name AS name,
       definer AS definer,
       event_type AS kind,
       execute_at AS execute_at,
       interval_value AS interval_value,
       interval_field AS interval_field,
       starts AS starts_at,
       ends AS ends_at,
       status AS status,
       event_comment AS comment
FROM information_schema.events
WHERE event_schema = $1
ORDER BY event_name
