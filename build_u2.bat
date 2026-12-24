bin\packdir.exe -src Blue.Server -out server-0.1.0.pq -name Soulshale
set CARGO_BUILD_JOBS=8
bin\bluesphere.exe -profile debug -log-lvl 5