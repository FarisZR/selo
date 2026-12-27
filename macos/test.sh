#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")"
./native.sh
swiftc -I build -L build -lselo_ffi -Xlinker -rpath -Xlinker "$PWD/build" \
    build/SeloEngine.swift Events.swift AgentAPI.swift build/SeloCLI.swift CLI.swift Tests/EngineSmoke.swift -o build/EngineSmoke
build/EngineSmoke
