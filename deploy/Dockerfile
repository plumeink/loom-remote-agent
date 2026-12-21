FROM golang:1.26-bookworm AS golang
FROM rust:1-bookworm AS builder
RUN apt-get update && apt-get install -y --no-install-recommends python3
COPY --from=golang /usr/local/go /usr/local/go
ARG GOPROXY=https://proxy.golang.org,direct
ENV GOPROXY=${GOPROXY}
ENV PATH="/usr/local/go/bin:$PATH"
WORKDIR /src
COPY loom-core/ loom-core/
COPY loom-oi/ loom-oi/
COPY loom-remote-agent/ loom-remote-agent/
ARG REUSE_OI=no
RUN if [ "$REUSE_OI" = yes ]; then mode=--reuse-oi; else mode=; fi && \
    python3 loom-remote-agent/scripts/build_release.py --out /dist $mode

FROM python:3.13-slim-bookworm
RUN apt-get update && apt-get install -y --no-install-recommends openssl ca-certificates bash && rm -rf /var/lib/apt/lists/*
COPY --from=builder /dist/ /opt/loom/
COPY loom-remote-agent/scripts/deploy.py /opt/deploy.py
ENTRYPOINT ["python","-u","/opt/deploy.py"]
