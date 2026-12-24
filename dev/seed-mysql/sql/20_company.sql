-- Staff (self-references and a cycle between two tables), support tickets and the audit log.
USE hr;

CREATE TABLE departments (
  id INT PRIMARY KEY,
  name VARCHAR(40) NOT NULL UNIQUE,
  head_id INT NULL
);

CREATE TABLE employees (
  id INT PRIMARY KEY,
  department_id INT NOT NULL,
  manager_id INT NULL,
  full_name VARCHAR(100) NOT NULL,
  salary DECIMAL(10, 2) NOT NULL,
  hired_on DATE NOT NULL,
  shift_start TIME NOT NULL,
  CONSTRAINT employees_department FOREIGN KEY (department_id) REFERENCES departments (id),
  CONSTRAINT employees_manager FOREIGN KEY (manager_id) REFERENCES employees (id),
  CONSTRAINT employees_salary CHECK (salary > 0)
);

INSERT INTO departments (id, name) VALUES
  (1, 'Sales'), (2, 'Warehouse'), (3, 'Support'), (4, 'Engineering'), (5, 'Finance');

INSERT INTO employees (id, department_id, manager_id, full_name, salary, hired_on, shift_start)
SELECT i, 1 + (i - 1) % 5, IF(i <= 5, NULL, 1 + (i - 1) % 5),
  CONCAT('Employee ', i),
  30000 + seed.r(i, 80, 60000),
  DATE('2015-01-01') + INTERVAL seed.r(i, 81, 3600) DAY,
  SEC_TO_TIME(3600 * (6 + seed.r(i, 82, 5)))
FROM seed.n WHERE i <= 200
ORDER BY i;

UPDATE departments SET head_id = id;
ALTER TABLE departments ADD CONSTRAINT departments_head FOREIGN KEY (head_id) REFERENCES employees (id);

USE support;

CREATE TABLE tickets (
  id INT AUTO_INCREMENT PRIMARY KEY,
  customer_id INT NOT NULL,
  subject VARCHAR(150) NOT NULL,
  state ENUM('open', 'waiting', 'closed') NOT NULL,
  opened_at DATETIME NOT NULL,
  CONSTRAINT tickets_customer FOREIGN KEY (customer_id) REFERENCES shop.customers (id)
) COMMENT 'Has a foreign key into another database';

CREATE TABLE messages (
  id INT AUTO_INCREMENT PRIMARY KEY,
  ticket_id INT NOT NULL,
  from_staff BOOLEAN NOT NULL,
  body MEDIUMTEXT NOT NULL,
  attachment BLOB NULL,
  CONSTRAINT messages_ticket FOREIGN KEY (ticket_id) REFERENCES tickets (id) ON DELETE CASCADE
);

INSERT INTO tickets (id, customer_id, subject, state, opened_at)
SELECT i, 1 + seed.r(i, 90, 20000),
  ELT(1 + seed.r(i, 91, 4), 'Where is my order?', 'Item arrived damaged', 'Change of address', 'Refund request'),
  ELT(1 + seed.r(i, 92, 3), 'open', 'waiting', 'closed'),
  TIMESTAMP('2025-01-01') + INTERVAL seed.r(i, 93, 31000000) SECOND
FROM seed.n WHERE i <= 2000;

INSERT INTO messages (ticket_id, from_staff, body, attachment)
SELECT t.id, m.k % 2 = 0,
  REPEAT('Thank you for getting in touch about this. ', 1 + seed.r(t.id * 10 + m.k, 94, 20)),
  IF(seed.r(t.id * 10 + m.k, 95, 25) = 0, UNHEX(SHA2(CONCAT('file:', t.id), 256)), NULL)
FROM tickets t JOIN (SELECT 1 AS k UNION ALL SELECT 2 UNION ALL SELECT 3) m
WHERE m.k <= 1 + seed.r(t.id, 96, 3)
ORDER BY t.id, m.k;

USE audit;

CREATE TABLE price_changes (
  id BIGINT AUTO_INCREMENT PRIMARY KEY,
  product_id INT NOT NULL,
  old_price DECIMAL(10, 2) NOT NULL,
  new_price DECIMAL(10, 2) NOT NULL,
  changed_by VARCHAR(100) NOT NULL,
  changed_at TIMESTAMP(3) NOT NULL DEFAULT CURRENT_TIMESTAMP(3)
) COMMENT 'Written by the trigger on shop.products';
