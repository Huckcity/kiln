# Kiln FHIR validator: a static binary on distroless (CA certificates, /tmp, non-root user).
# Built by .github/workflows/release.yml from the release's musl binaries.
FROM busybox:1.36 AS prep
RUN mkdir -p /out/packages /out/config

FROM gcr.io/distroless/static-debian12:nonroot
ARG TARGETARCH
COPY --from=prep --chown=65532:65532 /out/packages /packages
COPY --from=prep --chown=65532:65532 /out/config /home/nonroot/.config/kiln
COPY dist/${TARGETARCH}/kiln /usr/local/bin/kiln
ENV KILN_PACKAGE_CACHE=/packages \
    KILN_CONFIG=/home/nonroot/.config/kiln
VOLUME ["/packages"]
EXPOSE 8080
ENTRYPOINT ["/usr/local/bin/kiln"]
CMD ["serve", "--port", "8080"]
LABEL org.opencontainers.image.title="Kiln" \
      org.opencontainers.image.description="Fast, standalone FHIR validator: CLI and HTTP \$validate server" \
      org.opencontainers.image.source="https://github.com/Huckcity/kiln" \
      org.opencontainers.image.url="https://kilnfhir.com/" \
      org.opencontainers.image.licenses="AGPL-3.0-or-later"
