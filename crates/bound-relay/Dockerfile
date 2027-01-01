# Build from the top of the repository: docker build -f crates/bound-relay/Dockerfile .
FROM rust:1-alpine AS build
RUN apk add --no-cache musl-dev
WORKDIR /src
COPY Cargo.toml Cargo.lock ./
COPY crates ./crates
COPY .cargo ./.cargo
RUN CARGO_PROFILE_RELEASE_STRIP=symbols cargo build --release --locked -p bound-relay
RUN mkdir /empty

FROM scratch
COPY --from=build /src/target/release/bound-relay /bound-relay
COPY --from=build --chown=10001:10001 /empty /data
# Only /data can be written to. SQLite needs room for temporary files to clean up a large database.
ENV SQLITE_TMPDIR=/data
USER 10001:10001
VOLUME /data
EXPOSE 8080 9090
HEALTHCHECK --interval=30s --timeout=5s --start-period=30s CMD ["/bound-relay", "healthcheck"]
ENTRYPOINT ["/bound-relay"]
