# Build with stock Cargo

CI and Documentation use stock Cargo without a compiler wrapper on the self-hosted `vps` runners. Release builds use a fresh target directory and no build cache.
