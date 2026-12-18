SELECT user AS name,
       host AS host,
       'N' AS locked,
       is_role AS is_role
FROM mysql.user
ORDER BY user, host
