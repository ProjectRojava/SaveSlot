DROP TABLE IF EXISTS no_pk;
CREATE TABLE no_pk (a int, b text);
INSERT INTO no_pk VALUES (1, 'x'), (1, 'x'), (NULL, NULL);
