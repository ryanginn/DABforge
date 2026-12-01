# Self-contained image build: the web UI, the binary and the runtime image in one go.
FROM node:24-trixie-slim AS web
WORKDIR /web
COPY web/package.json web/package-lock.json ./
RUN npm ci --no-audit --no-fund
COPY web/ ./
RUN npm run build

FROM rust:1-slim-trixie AS build
RUN apt-get update && apt-get install -y --no-install-recommends g++ pkg-config libfaad-dev libopus-dev git \
    && rm -rf /var/lib/apt/lists/*
WORKDIR /src
COPY . .
COPY --from=web /web/dist web/dist
RUN cargo build --release -p dabforge

FROM debian:trixie-slim
RUN apt-get update && apt-get install -y --no-install-recommends ca-certificates libfaad2 libopus0 \
    && rm -rf /var/lib/apt/lists/*
COPY --from=build /src/target/release/dabforge /usr/local/bin/dabforge
# the licence of the AAC encoder built into the program goes with it
COPY --from=build /src/third_party/fdk-aac-dab/NOTICE /usr/share/doc/dabforge/NOTICE-fdk-aac.txt
ENTRYPOINT ["dabforge"]
CMD ["--help"]
