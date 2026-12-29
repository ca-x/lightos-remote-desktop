package main

import (
	"bytes"
	"compress/gzip"
	"crypto/sha256"
	"encoding/hex"
	"net/http"
	"os"
	"path/filepath"
	"strings"
	"sync"
	"time"
)

func viewerDirectory() string {
	if dir := os.Getenv("REMOTE_DESKTOP_VIEWER_DIR"); dir != "" {
		return dir
	}
	return "/lzcapp/pkg/content/viewer"
}

type viewerAsset struct {
	plain, compressed []byte
	mime              string
}
type viewerBundle struct {
	revision string
	page     string
	files    map[string]viewerAsset
}

// Match the host's digest of the uncompressed pair. Keep the bytes together
// with their digest so replacing files cannot serve a new build under an old URL.
var viewer = sync.OnceValue(func() viewerBundle {
	files := make(map[string]viewerAsset, 2)
	sum := sha256.New()
	for _, name := range []string{"app.js", "style.css"} {
		data, err := os.ReadFile(filepath.Join(viewerDirectory(), name))
		if err != nil || len(data) == 0 {
			return viewerBundle{}
		}
		mime := "text/javascript; charset=utf-8"
		if name == "style.css" {
			sum.Write([]byte{0})
			mime = "text/css; charset=utf-8"
		}
		sum.Write(data)
		var buf bytes.Buffer
		zip := gzip.NewWriter(&buf)
		if _, err := zip.Write(data); err != nil {
			return viewerBundle{}
		}
		if err := zip.Close(); err != nil {
			return viewerBundle{}
		}
		files[name] = viewerAsset{data, buf.Bytes(), mime}
	}
	bundle := viewerBundle{revision: hex.EncodeToString(sum.Sum(nil)), files: files}
	// The manager and the device package are produced by the same viewer
	// build. Never use an old or incomplete entry point with newer assets.
	for _, name := range []string{"video-worker.js", "audio-worker.js", "audio-worklet.js"} {
		if info, err := os.Stat(filepath.Join(viewerDirectory(), name)); err != nil || !info.Mode().IsRegular() || info.Size() == 0 {
			return viewerBundle{}
		}
	}
	data, err := os.ReadFile(filepath.Join(viewerDirectory(), "index.html"))
	if err == nil && len(data) <= 2<<20 {
		page := string(data)
		if strings.Contains(page, "__LIGHTOS_VERSION__") && strings.Contains(page, `src="./app.js"`) && strings.Contains(page, `href="./style.css"`) {
			bundle.page = strings.NewReplacer(`src="./app.js"`, `src="/viewer/app.js?v=`+bundle.revision+`"`, `href="./style.css"`, `href="/viewer/style.css?v=`+bundle.revision+`"`).Replace(page)
		}
	}
	return bundle
})

// Older runtimes and builds with different assets keep their own relative URLs.
func localViewerLinks(page string) string {
	rev := viewer().revision
	if rev == "" {
		return page
	}
	js := "app.js?v=" + rev
	css := "style.css?v=" + rev
	if !strings.Contains(page, `src="./`+js+`"`) || !strings.Contains(page, `href="./`+css+`"`) {
		return page
	}
	return strings.NewReplacer(`src="./`+js+`"`, `src="/viewer/`+js+`"`, `href="./`+css+`"`, `href="/viewer/`+css+`"`).Replace(page)
}

func viewerHandler() http.Handler {
	fallback := http.FileServer(http.Dir(viewerDirectory()))
	return http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		name := r.URL.Path
		if name == "" || name == "index.html" {
			http.NotFound(w, r)
			return
		}
		bundle := viewer()
		file, ok := bundle.files[name]
		if !ok || r.URL.RawQuery != "v="+bundle.revision {
			fallback.ServeHTTP(w, r)
			return
		}
		w.Header().Set("Vary", "Accept-Encoding")
		w.Header().Set("Cache-Control", "private, max-age=31536000, immutable")
		w.Header().Set("Content-Type", file.mime)
		data := file.plain
		for coding := range strings.SplitSeq(r.Header.Get("Accept-Encoding"), ",") {
			if strings.EqualFold(strings.TrimSpace(coding), "gzip") && r.Header.Get("Range") == "" {
				data = file.compressed
				w.Header().Set("Content-Encoding", "gzip")
				break
			}
		}
		http.ServeContent(w, r, name, time.Time{}, bytes.NewReader(data))
	})
}
