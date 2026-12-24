SELECT table_name AS table_name,
       check_option AS check_option,
       definer AS definer
FROM information_schema.views
WHERE table_schema = $1
