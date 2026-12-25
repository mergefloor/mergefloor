FROM rust:1.100-slim-bookworm AS build
WORKDIR /app
COPY . .
RUN cargo build --release --locked --package mergefloor && mkdir /data

FROM gcr.io/distroless/cc-debian12
COPY --from=build /app/target/release/mergefloor /usr/local/bin/mergefloor
COPY --from=build /app/LICENSE.md /
# The user of the older images also had the number 1000, so an old volume still works.
COPY --from=build --chown=1000:1000 /data /data
USER 1000:1000
ENV HOST=0.0.0.0 DB_PATH=/data/mergefloor.db
VOLUME /data
EXPOSE 4870
ENTRYPOINT ["/usr/local/bin/mergefloor"]
