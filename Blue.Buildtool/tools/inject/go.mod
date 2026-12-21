module main

require (
	github.com/klauspost/compress v1.21.0 // indirect
)

require buildtool/selfdata v0.0.0
replace buildtool/selfdata => ../../slfdata

go 1.27.4
