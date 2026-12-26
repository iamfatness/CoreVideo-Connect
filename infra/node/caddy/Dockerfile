# Caddy for cloud nodes, with the layer4 app (github.com/mholt/caddy-l4) so 443 also carries TURN
# over TLS (infra/node/Caddyfile, README "TURN over TLS on 443"). The AMI builder and boot-test.sh
# build it with this directory as the whole context:
#
#   docker build -t corevideo-connect/caddy:node infra/node/caddy
#
# Reproducible: both base images by digest, Caddy and caddy-l4 by exact version. xcaddy picks every
# other module by Go's minimal version selection from those two go.mod files (deterministic), and
# the Go checksum database verifies every module it downloads. GOTOOLCHAIN=local: the builder's own
# Go, never a downloaded toolchain. Bump deliberately: change the versions and digests together and
# run infra/node/test/boot-test.sh and the `core turn` job.
FROM caddy:2.11.9-builder@sha256:409a9e515de42fb07fda78ac23b0c37f75d6a039858c399cad3de5c1c97eeeeb AS build
ENV GOTOOLCHAIN=local CGO_ENABLED=0
RUN xcaddy build v2.11.9 --with github.com/mholt/caddy-l4@v0.1.3 --output /caddy \
 && /caddy list-modules | grep -qx layer4

FROM caddy:2.11.9@sha256:ba5419d52b77fc3e52d78418342ed27f009d9d36dbae790d12a5dfbbde1b4ab7
COPY --from=build /caddy /usr/bin/caddy
