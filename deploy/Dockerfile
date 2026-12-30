# Build from the repository root: docker build -f deploy/Dockerfile -t hl-server .
FROM rust:1-trixie AS build
WORKDIR /src
# aws-lc is built from C source.
RUN apt-get update && apt-get install -y --no-install-recommends cmake clang && rm -rf /var/lib/apt/lists/*
COPY . .
RUN cargo build --release --locked -p hl-server --bin hl-server

FROM debian:trixie-slim
RUN apt-get update && apt-get install -y --no-install-recommends ca-certificates && rm -rf /var/lib/apt/lists/*
COPY --from=build /src/target/release/hl-server /usr/local/bin/hl-server
USER 65532:65532
ENV HL_LISTEN=0.0.0.0:8080
EXPOSE 8080
ENTRYPOINT ["/usr/local/bin/hl-server"]
