# MySQL with a realistic, deterministic data set baked in, for manual testing.
# See dev/seed-mysql/README.md. Throwaway credentials: never expose it beyond localhost.
#
#   docker build -t saveslot-seeded-mysql dev/seed-mysql
#   docker run -d -p 127.0.0.1:33306:3306 saveslot-seeded-mysql
FROM mysql:8.4

ENV MYSQL_ROOT_PASSWORD=root \
    MYSQL_USER=saveslot \
    MYSQL_PASSWORD=saveslot \
    MYSQL_DATABASE=shop \
    TZ=UTC

# The data directory is moved out of the base image's volume (/var/lib/mysql), so the data stays
# in the image and every new container starts from the same state. No binary log: nothing reads
# it here, and it would double the size of the seeded image.
RUN install -d -o mysql -g mysql -m 0750 /var/lib/mysqlseed \
    && printf '[mysqld]\ndatadir=/var/lib/mysqlseed\nskip-log-bin\n' > /etc/mysql/conf.d/seed.cnf

COPY sql/ /docker-entrypoint-initdb.d/

# Initialise at build time with the official entrypoint's own steps, then stop the server.
USER mysql
RUN bash -c '\
    source /usr/local/bin/docker-entrypoint.sh; \
    set -- mysqld; \
    mysql_check_config "$@"; \
    docker_setup_env "$@"; \
    docker_create_db_directories "$@"; \
    docker_verify_minimum_env; \
    docker_init_database_dir "$@"; \
    docker_temp_server_start "$@"; \
    docker_setup_db; \
    docker_process_init_files /docker-entrypoint-initdb.d/*; \
    docker_temp_server_stop'
USER root

# Over TCP: the temporary server of a first start listens on the socket only.
HEALTHCHECK --interval=2s --timeout=3s --retries=60 CMD mysqladmin ping -h 127.0.0.1 -uroot -proot --silent
