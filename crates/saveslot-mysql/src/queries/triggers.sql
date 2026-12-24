SELECT trigger_name AS name,
       event_manipulation AS event,
       event_object_table AS table_name,
       action_timing AS timing,
       definer AS definer
FROM information_schema.triggers
WHERE trigger_schema = $1
ORDER BY trigger_name
