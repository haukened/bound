FROM rust:1-alpine AS build
RUN apk add --no-cache musl-dev
WORKDIR /src
COPY Cargo.toml Cargo.lock ./
COPY src ./src
RUN cargo build --release --locked
RUN mkdir /empty

FROM scratch
COPY --from=build /src/target/release/bound-upload-test /bound-upload-test
COPY --from=build --chown=10001:10001 /empty /data
USER 10001:10001
VOLUME /data
EXPOSE 8080 9090
HEALTHCHECK --interval=30s --timeout=5s --start-period=30s CMD ["/bound-upload-test", "healthcheck"]
ENTRYPOINT ["/bound-upload-test"]
