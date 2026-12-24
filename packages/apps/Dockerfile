# Build root for the Taoci app packages: the Taoci release itself, bootstrapped from its own archive, plus the
# Build-Depends of every package. Built by build-debs.sh, which also makes the context (keyring, control files).
FROM debian:forky AS bootstrap
RUN apt-get update -qq && apt-get install -y -qq --no-install-recommends mmdebstrap ca-certificates >/dev/null
COPY taoci-archive-keyring.gpg /usr/share/keyrings/
ARG REL
# changes with the suites' InRelease files, so a moved suite is bootstrapped again and an unmoved one comes from the cache
ARG STAMP
RUN echo "suites $STAMP" \
 && for s in $REL $REL-updates $REL-security; do \
      echo "deb [signed-by=/usr/share/keyrings/taoci-archive-keyring.gpg] https://repo.taocilinux.org/taoci $s main"; \
    done > /sources.list \
 && mmdebstrap --variant=buildd --include=ca-certificates,git "$REL" /rootfs /sources.list

FROM scratch
COPY --from=bootstrap /rootfs /
COPY taoci-archive-keyring.gpg /usr/share/keyrings/
COPY control /control
RUN export DEBIAN_FRONTEND=noninteractive && apt-get update -qq \
 && for d in /control/*; do apt-get build-dep -y -qq --no-install-recommends "$d" >/dev/null || exit 1; done \
 && rm -rf /var/lib/apt/lists/* /var/cache/apt/archives/*.deb
