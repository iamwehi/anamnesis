# Build from the repository root: docker build -f deploy/Dockerfile -t anamnesis-server .
FROM rust:1-trixie AS build
WORKDIR /src
# aws-lc, which provides TLS, is built from C source.
RUN apt-get update && apt-get install -y --no-install-recommends cmake clang && rm -rf /var/lib/apt/lists/*
COPY Cargo.toml Cargo.lock ./
COPY crates ./crates
# Without the feature `test-support`, which a release build refuses anyway.
RUN cargo build --release --locked -p anamnesis-server --bin anamnesis-server \
 && mkdir -p /out/data/blobs && cp target/release/anamnesis-server /out/

# No shell and no package manager. Includes CA certificates and runs as uid 65532.
FROM gcr.io/distroless/cc-debian13:nonroot
COPY --from=build /out/anamnesis-server /usr/local/bin/anamnesis-server
# For ANAMNESIS_BLOB_BACKEND=local.
COPY --from=build --chown=65532:65532 /out/data /data
ENV ANAMNESIS_LISTEN=0.0.0.0:8080
EXPOSE 8080
HEALTHCHECK --interval=30s --timeout=5s --start-period=20s CMD ["/usr/local/bin/anamnesis-server", "healthcheck"]
ENTRYPOINT ["/usr/local/bin/anamnesis-server"]
