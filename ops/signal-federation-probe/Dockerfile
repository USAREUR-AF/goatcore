# Build + run image for signal-federation-probe.
# Multi-arch via the runtime-static base (ADR 1220): no shell, no package
# manager in the runtime image. The build stage is the Go 1.26.12 toolchain
# image, which ships the Go Cryptographic Module v1.0.0 snapshot that
# GOFIPS140 names (lib/fips140/), as ops/goat-id-console/Dockerfile.
#
# The runtime base is a build argument named for its role; the default is
# the public image in ops/base-images/ (docs/design/base-images.md).
ARG BASE_RUNTIME_STATIC=cgr.dev/chainguard/static:latest@sha256:fc42af33e643f20d08baf03cddcc1c02ba57052dfb02edb0d79f3fc47bcea8d9

FROM golang:1.27.0-bookworm@sha256:ded31c68586d2e49e760acc2e65a884b23d032e9bbbed0ae0c55abd3fcaf4452 AS build
WORKDIR /src
COPY go.mod go.sum ./
RUN go mod download
COPY main.go fips.go ./
# The Go Cryptographic Module v1.0.0 (CMVP certificate 5247); fips.go sets fips140=only.
ENV GOFIPS140=v1.0.0-c2097c7c
RUN CGO_ENABLED=0 GOOS=linux go build -trimpath -ldflags="-s -w" -o /signal-federation-probe .

FROM ${BASE_RUNTIME_STATIC}
COPY --from=build /signal-federation-probe /signal-federation-probe
EXPOSE 9091
ENTRYPOINT ["/signal-federation-probe"]
