# advisory-watch: ADR 1340 decision 4. Run once per timer tick by the advisory-watch role.

FROM golang:1.27.4-alpine@sha256:0a5f7fe796599ff487605987432e7619ae45beeb2fba4c2ce0b907879932aebf AS builder
ARG GOPROXY=https://proxy.golang.org,direct
WORKDIR /src
COPY go.mod go.sum ./
RUN go mod download
COPY *.go ./
# The Go Cryptographic Module v1.0.0 (CMVP certificate 5247); fips.go sets fips140=only.
ENV GOFIPS140=v1.0.0-c2097c7c
RUN CGO_ENABLED=0 GOOS=linux go build -trimpath -ldflags="-s -w" -o /out/advisory-watch .

FROM gcr.io/distroless/static:nonroot
COPY --from=builder /out/advisory-watch /advisory-watch
USER nonroot:nonroot
ENTRYPOINT ["/advisory-watch"]
