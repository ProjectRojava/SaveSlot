CREATE DATABASE `s`;
CREATE SEQUENCE `s`.`ids` START WITH 10 INCREMENT BY 5 MINVALUE 1 MAXVALUE 1000 CACHE 20 CYCLE;
CREATE DEFINER=`root`@`%` FUNCTION `s`.`twice`(n int) RETURNS int DETERMINISTIC
BEGIN
  DECLARE r int;
  SET r = n * 2;
  RETURN r;
END;
CREATE TABLE `s`.`child` (
    `id` bigint NOT NULL AUTO_INCREMENT,
    `parent_id` int unsigned NOT NULL,
    `qty` int NOT NULL DEFAULT 1,
    `total` int GENERATED ALWAYS AS (`qty` * 2) STORED,
    `label` varchar(40) GENERATED ALWAYS AS (concat('c', `qty`)) VIRTUAL,
    `note` varchar(200) COMMENT 'it''s free text',
    `secret` varchar(10) INVISIBLE,
    `touched` timestamp(3) NULL DEFAULT CURRENT_TIMESTAMP(3) ON UPDATE CURRENT_TIMESTAMP(3),
    PRIMARY KEY (`id`),
    CONSTRAINT `qty_positive` CHECK (`qty` >= 0),
    KEY `child_prefix` (`note`(20)),
    KEY `child_desc` (`qty` DESC, `parent_id`),
    KEY `child_expr` ((lower(`note`))),
    FULLTEXT KEY `child_ft` (`note`),
    KEY `child_hash` (`qty`) USING HASH
) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_general_ci ROW_FORMAT=DYNAMIC AUTO_INCREMENT=100;
CREATE TABLE `s`.`parent` (
    `id` int unsigned NOT NULL AUTO_INCREMENT,
    `code` varchar(20) NOT NULL,
    PRIMARY KEY (`id`),
    UNIQUE KEY `parent_code` (`code`)
) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_bin ROW_FORMAT=DYNAMIC AUTO_INCREMENT=100 COMMENT='the parents';
ALTER TABLE `s`.`child` ADD CONSTRAINT `child_parent` FOREIGN KEY (`parent_id`) REFERENCES `s`.`parent` (`id`) ON DELETE CASCADE ON UPDATE RESTRICT;
CREATE ALGORITHM=UNDEFINED DEFINER=`root`@`%` SQL SECURITY DEFINER VIEW `s`.`v` AS select `child`.`id` AS `id` from `child`;
CREATE DEFINER=`root`@`%` TRIGGER `s`.`bump` BEFORE INSERT ON `s`.`child` FOR EACH ROW SET NEW.qty = NEW.qty + 1;
CREATE DEFINER=`root`@`%` EVENT `s`.`purge` ON SCHEDULE EVERY 1 DAY STARTS '2030-01-01 00:00:00' ON COMPLETION NOT PRESERVE ENABLE DO DELETE FROM child WHERE qty = 0;
