module main

require (
	buildtool/packq v0.0.0
	gitignore v0.0.0
)

require (
	github.com/klauspost/compress v1.21.0 // indirect
	google.golang.org/protobuf v1.36.12 // indirect
)

replace buildtool/packq => ../../pack
replace gitignore => ../../gitignore

go 1.27.4
