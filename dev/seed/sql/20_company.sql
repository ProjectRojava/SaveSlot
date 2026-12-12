CREATE TABLE hr.department (id int PRIMARY KEY, name text NOT NULL UNIQUE, manager_id int);
CREATE TABLE hr.employee (
  id int PRIMARY KEY,
  department_id int NOT NULL REFERENCES hr.department (id),
  manager_id int REFERENCES hr.employee (id),
  full_name text NOT NULL,
  email shop.email NOT NULL UNIQUE,
  hired_on date NOT NULL,
  left_on date,
  skills text[],
  attributes hstore
);
-- A cycle between the two tables: departments have a manager, employees a department.
ALTER TABLE hr.department ADD CONSTRAINT department_manager_fk
  FOREIGN KEY (manager_id) REFERENCES hr.employee (id) DEFERRABLE INITIALLY DEFERRED;

INSERT INTO hr.department (id, name)
SELECT i, (ARRAY['Engineering','Finance','Legal','Marketing','Operations','People','Sales','Support'])[i]
FROM generate_series(1, 8) i;
INSERT INTO hr.employee
SELECT i, 1 + (i - 1) % 8,
  CASE WHEN i > 8 THEN 1 + (i - 9) / 6 END,
  'Employee ' || i, 'employee' || i || '@example.com',
  date '2018-01-01' + seed.r(i, 100, 2500),
  CASE WHEN i > 8 AND seed.r(i, 101, 15) = 0 THEN date '2025-03-01' + seed.r(i, 102, 200) END,
  CASE seed.r(i, 103, 3) WHEN 0 THEN NULL WHEN 1 THEN ARRAY['sql'] ELSE ARRAY['rust','sql','ops'] END,
  hstore(ARRAY['desk', (seed.r(i, 104, 300))::text, 'remote', (seed.r(i, 105, 2) = 1)::text])
FROM generate_series(1, 500) i;
UPDATE hr.department SET manager_id = id;

CREATE TABLE hr.salary (
  employee_id int NOT NULL REFERENCES hr.employee (id),
  during daterange NOT NULL,
  amount numeric(10, 2) NOT NULL,
  currency char(3) NOT NULL DEFAULT 'EUR',
  PRIMARY KEY (employee_id, during),
  CONSTRAINT salary_no_overlap EXCLUDE USING gist (employee_id WITH =, during WITH &&)
);
INSERT INTO hr.salary (employee_id, during, amount)
SELECT e, daterange(date '2023-01-01' + (y * 365), CASE WHEN y < 2 THEN date '2023-01-01' + ((y + 1) * 365) END),
  40000 + seed.r(e, 110, 60000) + y * 2500
FROM generate_series(1, 500) e CROSS JOIN generate_series(0, 2) y;

CREATE VIEW hr.org_chart AS
WITH RECURSIVE t AS (
  SELECT id, full_name, manager_id, 1 AS depth FROM hr.employee WHERE manager_id IS NULL
  UNION ALL
  SELECT e.id, e.full_name, e.manager_id, t.depth + 1 FROM hr.employee e JOIN t ON e.manager_id = t.id
)
SELECT * FROM t;

CREATE SEQUENCE support.ticket_number START 1000;
CREATE TABLE support.ticket (
  number int PRIMARY KEY DEFAULT nextval('support.ticket_number'),
  customer_id bigint NOT NULL REFERENCES shop.customer (id),
  order_id bigint REFERENCES shop.orders (id),
  assignee_id int REFERENCES hr.employee (id),
  subject text NOT NULL,
  state text NOT NULL CHECK (state IN ('open', 'waiting', 'closed')),
  priority int NOT NULL DEFAULT 3 CHECK (priority BETWEEN 1 AND 5),
  opened_at timestamptz NOT NULL,
  first_response interval
);
ALTER SEQUENCE support.ticket_number OWNED BY support.ticket.number;
INSERT INTO support.ticket (customer_id, order_id, assignee_id, subject, state, priority, opened_at, first_response)
SELECT o.customer_id, CASE WHEN seed.r(i, 120, 4) > 0 THEN o.id END,
  CASE WHEN seed.r(i, 121, 10) > 0 THEN 1 + seed.r(i, 122, 500) END,
  seed.pick(i, 123, ARRAY['Where is my order?','Refund request','Damaged item','Change address','Invoice missing','Password reset']),
  seed.pick(i, 124, ARRAY['open','waiting','closed','closed','closed']),
  1 + seed.r(i, 125, 5),
  o.placed_at + (1 + seed.r(i, 126, 200)) * interval '1 hour',
  CASE WHEN seed.r(i, 127, 8) > 0 THEN seed.r(i, 128, 5000) * interval '1 minute' END
FROM generate_series(1, 10000) i
JOIN shop.orders o ON o.id = 1 + seed.r(i, 129, 100000)
ORDER BY i;
CREATE INDEX ticket_open_idx ON support.ticket (priority, opened_at) WHERE state <> 'closed';

CREATE TABLE support.message (
  ticket_number int REFERENCES support.ticket (number) ON DELETE CASCADE,
  seq int,
  from_customer boolean NOT NULL,
  body text NOT NULL,
  PRIMARY KEY (ticket_number, seq)
);
INSERT INTO support.message
SELECT t.number, s, s % 2 = 1,
  CASE WHEN seed.r(t.number * 10 + s, 130, 500) = 0 THEN repeat('A very long message with many words in it. ', 500)
       ELSE seed.pick(t.number * 10 + s, 131, ARRAY['Hello, any news?','We are looking into it.',E'Line one\nLine two\ttabbed','Thanks!','Ça marche, merci.']) END
FROM support.ticket t CROSS JOIN LATERAL generate_series(1, 1 + seed.r(t.number, 132, 5)) s;
