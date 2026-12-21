module buildtool

go 1.27.4

require (
	diffapply v0.0.0
	packq v0.0.0
	selfdata v0.0.0
)

require (
	github.com/bluekeyes/go-gitdiff v0.9.0 // indirect
	github.com/klauspost/compress v1.21.0 // indirect
	google.golang.org/protobuf v1.36.12 // indirect
)

replace (
	diffapply => ../diff
	packq => ../pack
	selfdata => ../slfdata
)
