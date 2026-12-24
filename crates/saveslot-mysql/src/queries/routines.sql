SELECT routine_name AS name,
       routine_type AS kind,
       dtd_identifier AS returns,
       routine_body AS language,
       routine_comment AS comment,
       definer AS definer
FROM information_schema.routines
WHERE routine_schema = $1
ORDER BY routine_type, routine_name
