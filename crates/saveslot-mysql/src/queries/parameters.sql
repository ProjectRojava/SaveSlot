-- Position 0 is a function's return value, read from the routine itself.
SELECT specific_name AS routine_name,
       routine_type AS kind,
       ordinal_position AS param_position,
       parameter_mode AS mode,
       parameter_name AS name,
       dtd_identifier AS type_name
FROM information_schema.parameters
WHERE specific_schema = $1
  AND ordinal_position > 0
ORDER BY routine_type, specific_name, ordinal_position
