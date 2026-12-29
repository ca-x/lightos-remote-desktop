package main

import (
	"encoding/json"
	"html"
	"io"
	"net/http"
	"regexp"
	"strconv"
	"strings"
)

var desktopHeadEnd = regexp.MustCompile(`(?i)</head\s*>`)
var desktopTitle = regexp.MustCompile(`(?is)<title(?:\s[^>]*)?>(.*?)</title\s*>`)

func decorateDesktopPage(response *http.Response, user, name string, preview, managed bool) error {
	return decorateViewer(response, user, name, preview, managed, "")
}

// A verified consent.v1 host authenticates the HTTP request before we replace
// its fallback document. Keep its CSP, session mode and live capability checks.
func decorateViewer(response *http.Response, user, name string, preview, managed bool, consentVersion string) error {
	if response.StatusCode != http.StatusOK || !strings.Contains(response.Header.Get("Content-Type"), "text/html") || response.Header.Get("Content-Encoding") != "" {
		return nil
	}
	const limit = 2 << 20
	body, err := io.ReadAll(io.LimitReader(response.Body, limit+1))
	response.Body.Close()
	if err != nil {
		return err
	}
	if len(body) > limit {
		return http.ErrContentLength
	}
	page := localViewerLinks(string(body))
	if consentVersion != "" && viewer().page != "" {
		page = strings.ReplaceAll(viewer().page, "__LIGHTOS_VERSION__", html.EscapeString(consentVersion))
	}
	text := desktopHTML(page, user, name, preview, managed, false)
	// A LightOS instance has two entry points. Use the same stable instance
	// reference here as on a direct /remote-desktop/<ref>/ navigation.
	if preview && response.Request != nil && response.Request.URL != nil {
		path := strings.TrimSuffix(response.Request.URL.Path, "/index.html")
		if ref, ok := strings.CutPrefix(path, "/remote-desktop/"); ok {
			key := "instance-" + strings.TrimSuffix(ref, "/")
			if head := desktopHeadEnd.FindStringIndex(text); head != nil && targetPreference.MatchString("desktop-source-"+key) {
				text = text[:head[0]] + `<meta name="lazycat-desktop-target" content="` + html.EscapeString(key) + `">` + text[head[0]:]
			}
		}
	}
	response.Body = io.NopCloser(strings.NewReader(text))
	response.ContentLength = int64(len(text))
	response.Header.Set("Content-Length", strconv.Itoa(len(text)))
	response.Header.Del("ETag")
	return nil
}

func desktopHTML(text, user, name string, preview, managed, launch bool) string {
	if head := desktopHeadEnd.FindStringIndex(text); head != nil {
		index := head[0]
		// Seed the first layout with the account's current choice. The raw ID
		// and unrelated session data must never enter the page.
		prefs, _ := readPreferences(user)
		initial, _ := json.Marshal(prefs)
		extra := `<script defer src="/ios-close-button.js"></script><meta name="lazycat-controls" content="` + html.EscapeString(string(initial)) + `">`
		if name = strings.TrimSpace(name); name != "" && !strings.Contains(text, "data-lightos-remote-desktop-title") {
			title := html.EscapeString(name)
			if current := desktopTitle.FindStringSubmatchIndex(text[:index]); current != nil {
				start, end := current[2], current[3]
				text = text[:start] + title + text[end:]
				index += len(title) - (end - start)
			} else {
				extra += "<title>" + title + "</title>"
			}
			extra += `<meta name="lightos-desktop-name" content="` + title + `"><script defer src="/session-title.js"></script>`
		}
		if managed {
			mode := "true"
			if launch {
				mode = "launch"
			}
			extra += `<meta name="lazycat-managed-desktop" content="` + mode + `">`
		}
		if preview {
			extra += `<script defer src="/session-preview.js"></script>`
		}
		text = text[:index] + extra + text[index:]
	}
	return text
}

// Only serve the bundled UI for a matching managed build. Older, unverified
// or separately installed hosts keep their original navigation and assets.
func (c *runtimeCatalog) viewerVersion(agent map[string]any) string {
	if c == nil || viewer().page == "" {
		return ""
	}
	target, _ := agent["target"].(string)
	if target != "darwin-arm64" && target != "darwin-x64" && target != "win32-x64" {
		return ""
	}
	artifact, ok := c.Targets[target]
	if !ok || artifact.Version == "" || agent["version"] != artifact.Version || agent["binary_sha256"] != artifact.SHA256 || artifact.SHA256 == "" {
		return ""
	}
	permissions, _ := agent["permissions"].(map[string]any)
	if permissions["can_start"] != true || permissions["requesting"] == true {
		return ""
	}
	return artifact.Version
}

func writeManagedPage(w http.ResponseWriter, record hostRecord, version string) {
	// No credentials, transport setup or desktop content are carried by this
	// document. The start request and WebSocket still require live checks.
	page := strings.ReplaceAll(viewer().page, "__LIGHTOS_VERSION__", html.EscapeString(version))
	page = desktopHTML(page, record.owner, record.registration.displayName(), false, true, !record.desktopReady())
	w.Header().Set("Content-Type", "text/html; charset=utf-8")
	w.Header().Set("Cache-Control", "no-store")
	w.Header().Set("X-Content-Type-Options", "nosniff")
	w.Header().Set("X-Frame-Options", "SAMEORIGIN")
	w.Header().Set("Referrer-Policy", "no-referrer")
	w.Header().Set("Content-Security-Policy", "default-src 'none'; script-src 'self'; worker-src 'self'; style-src 'self'; connect-src 'self'; img-src 'self' blob: data:; frame-ancestors 'self'; base-uri 'none'; form-action 'none'")
	_, _ = io.WriteString(w, page)
}
