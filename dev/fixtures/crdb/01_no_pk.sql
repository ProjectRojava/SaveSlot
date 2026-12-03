-- CockroachDB adds a hidden rowid PK.
DROP TABLE IF EXISTS no_pk;
CREATE TABLE no_pk (a INT4, b STRING);
INSERT INTO no_pk VALUES (1, 'x'), (1, 'x'), (NULL, NULL);
