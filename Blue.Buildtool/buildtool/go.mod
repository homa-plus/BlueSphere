module buildtool

go 1.27.4

require (
	diffapply v0.0.0
	packq v0.0.0
	selfdata v0.0.0
	github.com/winfsp/cgofuse v1.6.0
)

require (
	github.com/bluekeyes/go-gitdiff v0.9.0 // indirect
	github.com/klauspost/compress v1.21.0
	google.golang.org/protobuf v1.36.12
)

replace (
	diffapply => ../diff
	packq => ../pack
	selfdata => ../slfdata
)
