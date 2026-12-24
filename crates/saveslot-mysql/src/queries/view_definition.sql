SELECT view_definition AS view_definition
FROM information_schema.views
WHERE table_schema = $1
  AND table_name = $2
