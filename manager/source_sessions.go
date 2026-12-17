package main

import (
	"context"
	"errors"
	"net/http"
	"net/http/httputil"
	"net/url"
	"strings"
	"time"
)

func (s *server) rememberSource(uid string, source desktopSource, target desktopTarget) desktopTarget {
	id := hostID(uid, "source:"+target.ID)
	registration := hostRegistration{ID: target.ID, Name: target.Name, Platform: target.Platform}
	registration.Desktop.Enabled, registration.Desktop.Ready = target.Enabled, target.Ready
	record := hostRecord{registration: registration, owner: uid, until: time.Now().Add(10 * time.Second), source: &source, sourceURL: target.URL}
	s.hosts.mu.Lock()
	s.hosts.hosts[id] = record
	s.hosts.mu.Unlock()
	target.ID, target.URL, target.Kind = id, "/desktop/"+id+"/", "instance"
	target.Permissions = map[string]any{"screen": "granted", "input": "granted", "can_start": true, "requesting": false}
	if stamp := previewStamp(id); stamp != "" {
		target.Preview = "/api/previews/" + id + "?v=" + stamp
	}
	return target
}

func (s *server) sourceSession(r *http.Request, id string) (hostRecord, error) {
	s.hosts.mu.Lock()
	cached, exists := s.hosts.hosts[id]
	s.hosts.mu.Unlock()
	if exists && cached.owner == owner(r) && cached.source != nil && cached.until.After(time.Now()) {
		return cached, nil
	}
	ctx, cancel := context.WithTimeout(r.Context(), 15*time.Second)
	defer cancel()
	for _, source := range s.sources {
		if exists && cached.source != nil && source.AppID != cached.source.AppID {
			continue
		}
		targets, err := source.targets(ctx, r.Header)
		if err != nil {
			continue
		}
		for _, target := range targets {
			remembered := s.rememberSource(owner(r), source, target)
			if remembered.ID == id {
				s.hosts.mu.Lock()
				record := s.hosts.hosts[id]
				s.hosts.mu.Unlock()
				return record, nil
			}
		}
	}
	return hostRecord{}, errors.New("desktop source is unavailable or no longer authorized")
}

// Keep machine-readable errors and WebSocket handshakes unchanged. A browser
// opening an unavailable desktop can wait here for the host to register again.
type desktopNavigation struct {
	http.ResponseWriter
	request    *http.Request
	id         string
	redirected bool
}

func (n *desktopNavigation) WriteHeader(status int) {
	if status == http.StatusConflict || status == http.StatusForbidden || status >= 500 {
		n.redirected = true
		destination := "/open.html?id=" + n.id + "&recover=1"
		if n.request.URL.Query().Get("from") == "lightos" {
			destination += "&from=lightos"
		}
		header := n.Header()
		header.Del("Content-Length")
		header.Del("Content-Encoding")
		header.Del("Content-Type")
		http.Redirect(n.ResponseWriter, n.request, destination, http.StatusSeeOther)
		return
	}
	n.ResponseWriter.WriteHeader(status)
}

func (n *desktopNavigation) Write(body []byte) (int, error) {
	if n.redirected {
		return len(body), nil
	}
	return n.ResponseWriter.Write(body)
}

func (s *server) desktop(w http.ResponseWriter, r *http.Request) {
	id, suffix, found := strings.Cut(strings.TrimPrefix(r.URL.Path, "/desktop/"), "/")
	if !found || !validHostID(id) {
		http.NotFound(w, r)
		return
	}
	if r.Method == http.MethodGet && (suffix == "" || suffix == "index.html") && strings.Contains(r.Header.Get("Accept"), "text/html") {
		w = &desktopNavigation{ResponseWriter: w, request: r, id: id}
	}
	if suffix == "viewer-input" {
		s.viewerInput(w, r, id)
		return
	}
	s.hosts.mu.Lock()
	record, exists := s.hosts.hosts[id]
	s.hosts.mu.Unlock()
	if exists && record.source == nil {
		s.hosts.proxy(w, r, s.runtimes)
		return
	}
	record, err := s.sourceSession(r, id)
	if err != nil {
		writeFailure(w, http.StatusForbidden, "desktop_unavailable")
		return
	}
	if !record.registration.Desktop.Ready {
		writeFailure(w, http.StatusConflict, "desktop_offline")
		return
	}
	upstream, err := url.Parse(record.sourceURL)
	if err != nil || r.Header.Get("X-HC-User-Ticket") == "" {
		writeFailure(w, 403, "source_authorization_required")
		return
	}
	if origin := r.Header.Get("Origin"); origin != "" && origin != "https://"+r.Host && origin != "http://"+r.Host {
		writeFailure(w, 403, "invalid_desktop_origin")
		return
	}
	internal := "app." + record.source.AppID + ".lzcx"
	ticket := r.Header.Get("X-HC-User-Ticket")
	basePath := strings.TrimRight(upstream.Path, "/") + "/"
	transport := &http.Transport{ResponseHeaderTimeout: 20 * time.Second}
	defer transport.CloseIdleConnections()
	proxy := &httputil.ReverseProxy{
		Director: func(req *http.Request) {
			req.URL.Scheme, req.URL.Host = "http", internal
			req.URL.Path, req.URL.RawPath = basePath+suffix, ""
			query := req.URL.Query()
			for key, values := range upstream.Query() {
				if _, exists := query[key]; !exists {
					query[key] = values
				}
			}
			req.URL.RawQuery = query.Encode()
			req.Host = internal
			for key := range req.Header {
				lower := strings.ToLower(key)
				if strings.HasPrefix(lower, "x-hc-") || lower == "cookie" || lower == "authorization" || lower == "lzc-auth-token" || lower == "lzc-api-auth-token" {
					req.Header.Del(key)
				}
			}
			req.Header.Set("X-HC-User-Ticket", ticket)
			req.Header.Set("X-Forwarded-Host", internal)
			if req.Header.Get("Origin") != "" {
				req.Header.Set("Origin", "http://"+internal)
			}
			// Let the transport decode gzip so HTML can be extended safely.
			req.Header.Del("Accept-Encoding")
		},
		Transport: transport, FlushInterval: -1,
		ModifyResponse: func(response *http.Response) error {
			if location := response.Header.Get("Location"); location != "" {
				resolved, err := upstream.Parse(location)
				if err == nil && (resolved.Host == upstream.Host || resolved.Host == internal) && strings.HasPrefix(resolved.Path, basePath) {
					response.Header.Set("Location", "/desktop/"+id+"/"+strings.TrimPrefix(resolved.Path, basePath))
				}
			}
			return decorateDesktopPage(response, record.owner, record.registration.Name, true, false)
		},
		ErrorHandler: func(w http.ResponseWriter, _ *http.Request, _ error) { writeFailure(w, 502, "desktop_unavailable") },
	}
	proxy.ServeHTTP(w, r)
}

func (s *server) preview(w http.ResponseWriter, r *http.Request) {
	id := r.PathValue("id")
	if !validHostID(id) {
		http.NotFound(w, r)
		return
	}
	s.hosts.mu.Lock()
	record, exists := s.hosts.hosts[id]
	s.hosts.mu.Unlock()
	if !exists || record.source != nil && r.Method == http.MethodPost && !record.until.After(time.Now()) {
		if _, err := s.sourceSession(r, id); err != nil {
			http.NotFound(w, r)
			return
		}
	}
	s.hosts.preview(w, r)
}
