// Prints Go's mime.TypeByExtension for the extensions a Vite build emits, so
// the Rust web-app port uses the same table this machine's Go does.
package main

import (
	"fmt"
	"mime"
)

func main() {
	for _, ext := range []string{
		".html", ".htm", ".js", ".mjs", ".css", ".json", ".svg", ".png", ".ico",
		".woff", ".woff2", ".ttf", ".txt", ".map", ".webmanifest", ".avif", ".webp",
	} {
		fmt.Printf("%s\t%q\n", ext, mime.TypeByExtension(ext))
	}
}
