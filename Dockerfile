# The image Commit runs from as pods: one program for the API, the worker and the migrations (deploy/pod.yaml).
# The programs for today's server come from deploy/shared-host/Dockerfile.
FROM rust:1.98.0-bookworm AS build
WORKDIR /src
COPY . .
ARG GIT_COMMIT_SHA=unknown
RUN GIT_COMMIT_SHA="$GIT_COMMIT_SHA" cargo build --release --locked -p silicon-commit --bin commit-server && \
    install -D target/release/commit-server /out/server

FROM gcr.io/distroless/cc-debian12:nonroot
COPY --from=build /out/server /server
# The API and the worker each run in a pod of their own, so both can use the same port.
ENV COMMIT_BIND_ADDR=0.0.0.0:8080 COMMIT_WORKER_BIND_ADDR=0.0.0.0:8080
EXPOSE 8080
ENTRYPOINT ["/server"]
CMD ["serve"]
