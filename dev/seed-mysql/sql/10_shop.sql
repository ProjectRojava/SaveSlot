-- The online shop. `shop` is the default database.
USE shop;

CREATE TABLE categories (
  id INT AUTO_INCREMENT PRIMARY KEY,
  parent_id INT NULL,
  name VARCHAR(60) NOT NULL,
  CONSTRAINT categories_parent FOREIGN KEY (parent_id) REFERENCES categories (id)
) COMMENT 'A two-level tree';

CREATE TABLE customers (
  id INT AUTO_INCREMENT PRIMARY KEY,
  email VARCHAR(120) NOT NULL UNIQUE,
  full_name VARCHAR(100) NOT NULL,
  status ENUM('active', 'blocked', 'pending') NOT NULL DEFAULT 'active',
  marketing SET('email', 'sms', 'post') NOT NULL DEFAULT '',
  credit DECIMAL(10, 2) NOT NULL DEFAULT 0,
  preferences JSON NULL,
  created_at TIMESTAMP NOT NULL,
  KEY customers_status (status, created_at)
) COMMENT 'People who have bought or signed up';

CREATE TABLE addresses (
  id INT AUTO_INCREMENT PRIMARY KEY,
  customer_id INT NOT NULL,
  kind ENUM('home', 'work') NOT NULL,
  city VARCHAR(60) NOT NULL,
  postcode CHAR(5) NOT NULL,
  location POINT NULL,
  CONSTRAINT addresses_customer FOREIGN KEY (customer_id) REFERENCES customers (id) ON DELETE CASCADE
);

CREATE TABLE products (
  id INT AUTO_INCREMENT PRIMARY KEY,
  sku CHAR(10) NOT NULL UNIQUE,
  category_id INT NOT NULL,
  name VARCHAR(120) NOT NULL,
  description TEXT,
  price DECIMAL(10, 2) NOT NULL,
  price_with_tax DECIMAL(10, 2) AS (ROUND(price * 1.2, 2)) STORED,
  active BOOLEAN NOT NULL DEFAULT TRUE,
  FULLTEXT KEY products_search (name, description),
  CONSTRAINT products_category FOREIGN KEY (category_id) REFERENCES categories (id),
  CONSTRAINT products_price CHECK (price > 0)
);

CREATE TABLE stock (
  warehouse CHAR(3) NOT NULL,
  product_id INT NOT NULL,
  quantity INT UNSIGNED NOT NULL,
  PRIMARY KEY (warehouse, product_id),
  CONSTRAINT stock_product FOREIGN KEY (product_id) REFERENCES products (id)
) COMMENT 'Composite key';

CREATE TABLE orders (
  id BIGINT AUTO_INCREMENT PRIMARY KEY,
  customer_id INT NOT NULL,
  status ENUM('new', 'paid', 'shipped', 'cancelled') NOT NULL,
  placed_at DATETIME NOT NULL,
  note VARCHAR(200) NULL,
  KEY orders_placed (placed_at),
  CONSTRAINT orders_customer FOREIGN KEY (customer_id) REFERENCES customers (id)
);

CREATE TABLE order_items (
  order_id BIGINT NOT NULL,
  line_no SMALLINT NOT NULL,
  product_id INT NOT NULL,
  quantity INT NOT NULL,
  unit_price DECIMAL(10, 2) NOT NULL,
  PRIMARY KEY (order_id, line_no),
  CONSTRAINT items_order FOREIGN KEY (order_id) REFERENCES orders (id) ON DELETE CASCADE,
  CONSTRAINT items_product FOREIGN KEY (product_id) REFERENCES products (id),
  CONSTRAINT items_quantity CHECK (quantity > 0)
);

CREATE TABLE payments (
  id BIGINT AUTO_INCREMENT PRIMARY KEY,
  order_id BIGINT NOT NULL,
  method ENUM('card', 'transfer', 'voucher') NOT NULL,
  amount DECIMAL(12, 2) NOT NULL,
  paid_at DATETIME(6) NOT NULL,
  reference BINARY(16) NOT NULL,
  CONSTRAINT payments_order FOREIGN KEY (order_id) REFERENCES orders (id)
);

CREATE TABLE reviews (
  id INT AUTO_INCREMENT PRIMARY KEY,
  product_id INT NOT NULL,
  customer_id INT NOT NULL,
  rating TINYINT NOT NULL,
  body TEXT NULL,
  UNIQUE KEY one_review (product_id, customer_id),
  CONSTRAINT reviews_product FOREIGN KEY (product_id) REFERENCES products (id),
  CONSTRAINT reviews_customer FOREIGN KEY (customer_id) REFERENCES customers (id),
  CONSTRAINT reviews_rating CHECK (rating BETWEEN 1 AND 5)
);

INSERT INTO categories (id, parent_id, name) VALUES
  (1, NULL, 'Home'), (2, NULL, 'Garden'), (3, NULL, 'Office'), (4, NULL, 'Toys'),
  (5, 1, 'Kitchen'), (6, 1, 'Bathroom'), (7, 2, 'Tools'), (8, 2, 'Furniture'),
  (9, 3, 'Stationery'), (10, 3, 'Electronics'), (11, 4, 'Games'), (12, 4, 'Outdoor');

INSERT INTO customers (id, email, full_name, status, marketing, credit, preferences, created_at)
SELECT i,
  CONCAT('customer', i, '@example.com'),
  CONCAT(ELT(1 + seed.r(i, 1, 10), 'Ana', 'Bruno', 'Chidi', 'Dana', 'Emil', 'Farah', 'Goran', 'Hana', 'Ivo', 'Jun'), ' ',
         ELT(1 + seed.r(i, 2, 10), 'Novak', 'Okafor', 'Silva', 'Haas', 'Ito', 'Larsen', 'Mbeki', 'Petrov', 'Quinn', 'Rossi')),
  ELT(1 + LEAST(seed.r(i, 3, 20), 2), 'blocked', 'pending', 'active'),
  seed.r(i, 4, 8),
  seed.r(i, 5, 50000) / 100,
  IF(seed.r(i, 6, 5) = 0, NULL, JSON_OBJECT('newsletter', seed.r(i, 7, 2) = 1, 'theme', ELT(1 + seed.r(i, 8, 3), 'light', 'dark', 'system'))),
  TIMESTAMP('2023-01-01') + INTERVAL seed.r(i, 9, 63000000) SECOND
FROM seed.n WHERE i <= 20000;

INSERT INTO addresses (customer_id, kind, city, postcode, location)
SELECT i, IF(k = 1, 'home', 'work'),
  ELT(1 + seed.r(i, 10 + k, 8), 'Lisbon', 'Zagreb', 'Lagos', 'Oslo', 'Osaka', 'Lima', 'Pune', 'Cork'),
  LPAD(seed.r(i, 12 + k, 100000), 5, '0'),
  ST_SRID(POINT(seed.r(i, 14 + k, 3600) / 10 - 180, seed.r(i, 16 + k, 1600) / 10 - 80), 0)
FROM seed.n JOIN (SELECT 1 AS k UNION ALL SELECT 2) kinds
WHERE i <= 20000 AND (k = 1 OR seed.r(i, 18, 4) = 0)
ORDER BY i, k;

INSERT INTO products (id, sku, category_id, name, description, price, active)
SELECT i,
  CONCAT('SKU-', LPAD(i, 6, '0')),
  5 + seed.r(i, 20, 8),
  CONCAT(ELT(1 + seed.r(i, 21, 8), 'Compact', 'Folding', 'Classic', 'Sturdy', 'Quiet', 'Solar', 'Bamboo', 'Steel'), ' ',
         ELT(1 + seed.r(i, 22, 8), 'lamp', 'chair', 'kettle', 'notebook', 'rake', 'puzzle', 'shelf', 'speaker'), ' ', i),
  REPEAT(CONCAT('A dependable item for everyday use, batch ', seed.r(i, 23, 900), '. '), 1 + seed.r(i, 24, 4)),
  (100 + seed.r(i, 25, 20000)) / 100,
  seed.r(i, 26, 20) <> 0
FROM seed.n WHERE i <= 500;

INSERT INTO stock (warehouse, product_id, quantity)
SELECT w.code, n.i, seed.r(n.i, w.salt, 400)
FROM seed.n n JOIN (SELECT 'LIS' AS code, 30 AS salt UNION ALL SELECT 'OSL', 31 UNION ALL SELECT 'PNQ', 32) w
WHERE n.i <= 500
ORDER BY w.code, n.i;

INSERT INTO orders (id, customer_id, status, placed_at, note)
SELECT i,
  1 + seed.r(i, 40, 20000),
  ELT(1 + LEAST(seed.r(i, 41, 12), 3), 'new', 'cancelled', 'paid', 'shipped'),
  TIMESTAMP('2024-01-01') + INTERVAL seed.r(i, 42, 63000000) SECOND,
  IF(seed.r(i, 43, 10) = 0, 'Please leave it with a neighbour.', NULL)
FROM seed.n WHERE i <= 100000;

INSERT INTO order_items (order_id, line_no, product_id, quantity, unit_price)
SELECT n.i, l.line_no, p.id, 1 + seed.r(n.i * 10 + l.line_no, 50, 4), p.price
FROM seed.n n
JOIN (SELECT 1 AS line_no UNION ALL SELECT 2 UNION ALL SELECT 3 UNION ALL SELECT 4) l
JOIN products p ON p.id = 1 + seed.r(n.i * 10 + l.line_no, 51, 500)
WHERE n.i <= 100000 AND l.line_no <= 1 + seed.r(n.i, 52, 4)
ORDER BY n.i, l.line_no;

INSERT INTO payments (order_id, method, amount, paid_at, reference)
SELECT o.id, ELT(1 + seed.r(o.id, 60, 3), 'card', 'transfer', 'voucher'), t.total,
  o.placed_at + INTERVAL seed.r(o.id, 61, 2000000000) MICROSECOND,
  UNHEX(MD5(CONCAT('payment:', o.id)))
FROM orders o
JOIN (SELECT order_id, SUM(quantity * unit_price) AS total FROM order_items GROUP BY order_id) t
  ON t.order_id = o.id
WHERE o.status IN ('paid', 'shipped')
ORDER BY o.id;

INSERT IGNORE INTO reviews (product_id, customer_id, rating, body)
SELECT 1 + seed.r(i, 70, 500), 1 + seed.r(i, 71, 20000), 1 + seed.r(i, 72, 5),
  IF(seed.r(i, 73, 3) = 0, NULL, ELT(1 + seed.r(i, 74, 4), 'Does the job.', 'Better than expected.', 'Arrived late, works well.', 'Would not buy it again.'))
FROM seed.n WHERE i <= 5000
ORDER BY i;

CREATE VIEW order_totals AS
SELECT o.id, o.customer_id, o.status, o.placed_at, SUM(i.quantity * i.unit_price) AS total
FROM orders o JOIN order_items i ON i.order_id = o.id
GROUP BY o.id, o.customer_id, o.status, o.placed_at;

CREATE VIEW active_customers AS
SELECT id, email, full_name, credit FROM customers WHERE status = 'active'
WITH CHECK OPTION;

DELIMITER //
CREATE FUNCTION order_total(order_id_in BIGINT) RETURNS DECIMAL(12, 2) READS SQL DATA
BEGIN
  RETURN (SELECT COALESCE(SUM(quantity * unit_price), 0) FROM order_items WHERE order_id = order_id_in);
END//

CREATE PROCEDURE cancel_order(IN order_id_in BIGINT)
BEGIN
  UPDATE orders SET status = 'cancelled' WHERE id = order_id_in AND status <> 'shipped';
END//

CREATE TRIGGER products_price_audit AFTER UPDATE ON products FOR EACH ROW
BEGIN
  IF NOT (OLD.price <=> NEW.price) THEN
    INSERT INTO audit.price_changes (product_id, old_price, new_price, changed_by)
    VALUES (NEW.id, OLD.price, NEW.price, USER());
  END IF;
END//
DELIMITER ;
