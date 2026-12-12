# PostgreSQL with a realistic, deterministic data set baked in, for manual and automated testing.
# See dev/seed/README.md. Throwaway credentials: never expose it beyond localhost.
#
#   docker build -t saveslot-seeded-postgres dev/seed
#   docker run -d -p 127.0.0.1:54323:5432 saveslot-seeded-postgres
#
# --build-arg SEED_SCALE=10 multiplies the big tables (tests expect the default, 1).
FROM postgres:18

ARG SEED_SCALE=1
ENV POSTGRES_USER=saveslot \
    POSTGRES_PASSWORD=saveslot \
    POSTGRES_DB=shopdb \
    TZ=UTC \
    PGTZ=UTC \
    PGDATA=/var/lib/pgseed/data

# Outside the base image's volume (/var/lib/postgresql), so the data stays in the image and every
# new container starts from the same state.
RUN install -d -o postgres -g postgres -m 0700 /var/lib/pgseed/data

COPY sql/ /docker-entrypoint-initdb.d/

# Initialise at build time with the official entrypoint's own steps, then stop the server.
USER postgres
RUN SEED_SCALE="$SEED_SCALE" bash -euo pipefail -c '\
    source /usr/local/bin/docker-entrypoint.sh; \
    docker_setup_env; \
    docker_create_db_directories; \
    docker_init_database_dir; \
    pg_setup_hba_conf postgres; \
    export PGPASSWORD="$POSTGRES_PASSWORD"; \
    docker_temp_server_start postgres; \
    docker_setup_db; \
    docker_process_init_files /docker-entrypoint-initdb.d/*; \
    docker_temp_server_stop'
USER root

HEALTHCHECK --interval=2s --timeout=3s --retries=30 CMD pg_isready -h 127.0.0.1 -U saveslot -d shopdb
