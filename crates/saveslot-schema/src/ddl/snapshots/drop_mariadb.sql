[destructive: the event is deleted] DROP EVENT IF EXISTS `s`.`purge`;
DROP VIEW IF EXISTS `s`.`v`;
ALTER TABLE `s`.`child` DROP FOREIGN KEY `child_parent`;
[destructive: the table and all its rows are deleted] DROP TABLE IF EXISTS `s`.`child`;
[destructive: the table and all its rows are deleted] DROP TABLE IF EXISTS `s`.`parent`;
[destructive: the routine is deleted] DROP FUNCTION IF EXISTS `s`.`twice`;
[destructive: the sequence and its current value are deleted] DROP SEQUENCE IF EXISTS `s`.`ids`;
[destructive: schema s is deleted] DROP DATABASE IF EXISTS `s`;
