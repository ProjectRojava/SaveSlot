-- `saveslot` can do everything, so that the administration views have something to show.
GRANT ALL PRIVILEGES ON *.* TO 'saveslot'@'%' WITH GRANT OPTION;

CREATE ROLE 'shop_reader';
GRANT SELECT ON shop.* TO 'shop_reader';
CREATE USER 'seed_readonly'@'%' IDENTIFIED BY 'readonly';
GRANT SELECT ON support.* TO 'seed_readonly'@'%';
GRANT 'shop_reader' TO 'seed_readonly'@'%';
SET DEFAULT ROLE 'shop_reader' TO 'seed_readonly'@'%';

-- Refresh the statistics, so sizes and row estimates are right from the first connection.
ANALYZE TABLE shop.categories, shop.customers, shop.addresses, shop.products, shop.stock,
  shop.orders, shop.order_items, shop.payments, shop.reviews, hr.departments, hr.employees,
  support.tickets, support.messages, analytics.events, legacy.import_log, legacy.country_codes,
  legacy.`Order`, legacy.counters, demo.type_zoo;

DROP DATABASE seed;
