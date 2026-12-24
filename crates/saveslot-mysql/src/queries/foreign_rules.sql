SELECT table_name AS table_name,
       constraint_name AS name,
       update_rule AS update_rule,
       delete_rule AS delete_rule,
       match_option AS match_option
FROM information_schema.referential_constraints
WHERE constraint_schema = $1
ORDER BY table_name, constraint_name
