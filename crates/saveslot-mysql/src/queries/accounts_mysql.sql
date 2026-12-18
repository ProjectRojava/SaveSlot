-- Needs SELECT on mysql.user and mysql.role_edges. A role is an account some other account is
-- granted, or one `CREATE ROLE` made: locked, with an expired password.
SELECT u.user AS name,
       u.host AS host,
       u.account_locked AS locked,
       IF(r.from_user IS NOT NULL OR (u.account_locked = 'Y' AND u.password_expired = 'Y'), 'Y', 'N') AS is_role
FROM mysql.user u
LEFT JOIN (SELECT DISTINCT from_user, from_host FROM mysql.role_edges) r
       ON r.from_user = u.user AND r.from_host = u.host
ORDER BY u.user, u.host
