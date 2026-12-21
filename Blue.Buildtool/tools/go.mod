module main

require (
	packq v0.0.0
	github.com/klauspost/compress v1.21.0 // indirect
)

replace packq => ../pack

require selfdata v0.0.0
replace selfdata => ../slfdata

go 1.27.4
