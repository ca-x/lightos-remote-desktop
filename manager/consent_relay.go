package main

import (
	"context"
	"crypto/sha256"
	"crypto/subtle"
	"encoding/hex"
	"encoding/json"
	"errors"
	"io"
	"net"
	"net/http"
	"net/http/httputil"
	"os"
	"path/filepath"
	"strings"
	"time"

	"github.com/gorilla/websocket"
	"github.com/ponzS/lightos-remote-desktop/manager/tunnel"
)

// This route is reached directly by the opted-in SYSTEM host over the box's
// verified HTTPS endpoint. Ordinary PC service registrations never carry the
// admission key or any viewer credentials for this mode.
const consentProtocol = "lightos-windows-consent.v1"
const consentKeyHeader = "X-LightOS-Consent-Key"
const consentAuthHeader = "X-LightOS-Consent-Host-Auth"

type consentEnrollment struct {
	Owner       string   `json:"owner"`
	Device      string   `json:"device"`
	Box         string   `json:"box"`
	Verifier    [32]byte `json:"verifier"`
	EmbeddedVDD bool     `json:"allow_embedded_vdd,omitempty"`
}

type consentBinding struct {
	consentEnrollment
	idle             []*consentStream
	streams          map[*consentStream]bool
	updatingUntil    time.Time
	retryUpdateAfter time.Time
}

type consentStream struct {
	net.Conn
	password string
	done     chan struct{}
	viewer   bool
}

func (c *consentBinding) matches(r hostRecord) bool {
	return c != nil && c.Owner == r.owner && c.Device == r.registration.DeviceID && c.Box == r.registration.BoxID
}

func (c *consentBinding) allows(r hostRecord) bool {
	return c.matches(r) && r.until.After(time.Now()) && r.accessEnabled() && !r.registration.Desktop.Enabled &&
		r.stop == nil && r.sessions == nil && !r.starting && !r.removal && !r.switchingRuntime() && !r.packageCommand
}

// The Windows relay serves the desktop while the regular controller is
// stopped. Count connected streams too, since the viewer can already be using one.
func (c *consentBinding) ready(r hostRecord) bool {
	return c.allows(r) && len(c.streams) != 0
}

func (c *consentBinding) closeStreams() {
	if c == nil {
		return
	}
	for stream := range c.streams {
		stream.Close()
	}
	c.idle = nil
}

func (h *hostRegistry) restoreConsent() {
	data, err := os.ReadFile(filepath.Join(storageDirectory(), "windows-consent.json"))
	if err != nil || len(data) > 256<<10 {
		return
	}
	var saved map[string]consentEnrollment
	if json.Unmarshal(data, &saved) != nil {
		return
	}
	for id, p := range saved {
		if validHostID(id) && p.Owner != "" && p.Device != "" && p.Box != "" && p.Verifier != [32]byte{} {
			h.consent[id] = &consentBinding{consentEnrollment: p, streams: make(map[*consentStream]bool)}
		}
	}
}

func (h *hostRegistry) saveConsent() error {
	dir := storageDirectory()
	if err := os.MkdirAll(dir, 0700); err != nil {
		return err
	}
	saved := make(map[string]consentEnrollment, len(h.consent))
	for id, binding := range h.consent {
		saved[id] = binding.consentEnrollment
	}
	blob, err := json.Marshal(saved)
	if err != nil {
		return err
	}
	p := filepath.Join(dir, "windows-consent.json")
	if err = os.WriteFile(p+".tmp", blob, 0600); err != nil {
		return err
	}
	return os.Rename(p+".tmp", p)
}

func (s *server) consentPeer(w http.ResponseWriter, req *http.Request) {
	h := s.hosts
	registration := req.PathValue("registration")
	if !validHostID(registration) || req.Header.Get("Sec-Fetch-Site") == "cross-site" {
		writeFailure(w, http.StatusForbidden, "device_unavailable")
		return
	}
	raw, err := hex.DecodeString(req.Header.Get(consentKeyHeader))
	if err != nil || len(raw) != 32 {
		writeFailure(w, http.StatusForbidden, "device_unavailable")
		return
	}
	verifier := sha256.Sum256(raw)
	id := hostID(owner(req), registration)
	h.mu.Lock()
	record, ok := h.hosts[id]
	binding := h.consent[id]
	verified := binding.matches(record) && subtle.ConstantTimeCompare(binding.Verifier[:], verifier[:]) == 1
	if !ok || record.owner != owner(req) || !record.until.After(time.Now()) || !record.isCurrentDevice(currentDeviceID(req)) || record.registration.Platform != "win32" || record.removal {
		h.mu.Unlock()
		writeFailure(w, http.StatusForbidden, "device_unavailable")
		return
	}
	switch req.PathValue("mode") {
	case "pair":
		if req.Method != http.MethodPost || (binding != nil && !verified) {
			h.mu.Unlock()
			writeFailure(w, http.StatusConflict, "consent_already_paired")
			return
		}
		var setup struct {
			EmbeddedVDD bool `json:"allow_embedded_vdd"`
		}
		if json.NewDecoder(io.LimitReader(req.Body, 256)).Decode(&setup) != nil {
			h.mu.Unlock()
			writeFailure(w, http.StatusBadRequest, "invalid_consent_scope")
			return
		}
		// Driver-only maintenance may extend a verified binding. It must
		// never recreate access that was revoked during installation.
		if setup.EmbeddedVDD && !verified {
			h.mu.Unlock()
			writeFailure(w, http.StatusConflict, "consent_unavailable")
			return
		}
		if !verified {
			binding = &consentBinding{consentEnrollment: consentEnrollment{Owner: record.owner, Device: record.registration.DeviceID, Box: record.registration.BoxID, Verifier: verifier}, streams: make(map[*consentStream]bool)}
			h.consent[id] = binding
			if err := h.saveConsent(); err != nil {
				delete(h.consent, id)
				h.mu.Unlock()
				writeFailure(w, http.StatusInternalServerError, "consent_unavailable")
				return
			}
			// Cut off the non-privileged controller before this profile can
			// become active. Its normal stop barrier remains authoritative.
			if record.sessions != nil || record.registration.Desktop.Enabled || record.starting {
				if err := h.requestDesktopStop(id, record); err != nil {
					delete(h.consent, id)
					_ = h.saveConsent()
					h.mu.Unlock()
					writeFailure(w, http.StatusConflict, "consent_unavailable")
					return
				}
			}
		}
		if setup.EmbeddedVDD && !binding.EmbeddedVDD {
			binding.EmbeddedVDD = true
			if err := h.saveConsent(); err != nil {
				binding.EmbeddedVDD = false
				h.mu.Unlock()
				writeFailure(w, http.StatusInternalServerError, "consent_unavailable")
				return
			}
		}
		h.mu.Unlock()
		w.WriteHeader(http.StatusNoContent)
	case "unpair":
		if req.Method != http.MethodPost || !verified {
			h.mu.Unlock()
			writeFailure(w, http.StatusForbidden, "device_unavailable")
			return
		}
		delete(h.consent, id)
		if err := h.saveConsent(); err != nil {
			h.consent[id] = binding
			h.mu.Unlock()
			writeFailure(w, http.StatusInternalServerError, "consent_unavailable")
			return
		}
		binding.closeStreams()
		h.mu.Unlock()
		w.WriteHeader(http.StatusNoContent)
	case "update":
		if !verified || req.Header.Get("Origin") != "" || !binding.allows(record) {
			h.mu.Unlock()
			writeFailure(w, http.StatusForbidden, "consent_unavailable")
			return
		}
		s.serviceUpdate(w, req, id, record, binding)
	case "relay":
		if !verified || req.Method != http.MethodGet || !binding.allows(record) || len(binding.streams) >= 12 {
			h.mu.Unlock()
			writeFailure(w, http.StatusConflict, "consent_unavailable")
			return
		}
		password := req.Header.Get(consentAuthHeader)
		b, err := hex.DecodeString(password)
		if err != nil || len(b) != 32 || req.Header.Get("Origin") != "" {
			h.mu.Unlock()
			writeFailure(w, http.StatusForbidden, "consent_unavailable")
			return
		}
		h.mu.Unlock()
		up := websocket.Upgrader{HandshakeTimeout: 5 * time.Second, Subprotocols: []string{consentProtocol}}
		ws, err := up.Upgrade(w, req, nil)
		if err != nil {
			return
		}
		if ws.Subprotocol() != consentProtocol {
			ws.Close()
			return
		}
		local, bridge := net.Pipe()
		remote := tunnel.NewStream(ws)
		conn := &consentStream{Conn: local, password: password, done: make(chan struct{})}
		h.mu.Lock()
		current := h.hosts[id]
		if h.consent[id] != binding || !current.sameDevice(record) || current.registration.ControlService != record.registration.ControlService || !binding.allows(current) || len(binding.streams) >= 12 {
			h.mu.Unlock()
			conn.Close()
			bridge.Close()
			remote.Close()
			return
		}
		if binding.updatingUntil.After(time.Now()) && s.runtimes.WindowsService != nil &&
			req.Header.Get(serviceRevisionHeader) == s.runtimes.WindowsService.version() {
			binding.updatingUntil = time.Time{}
		}
		binding.streams[conn] = true
		binding.idle = append(binding.idle, conn)
		h.mu.Unlock()
		// Reading while a stream is idle observes gateway shutdown even before
		// a request acquires it. net.Pipe keeps this bridge bounded.
		finished := make(chan struct{}, 2)
		go func() { _, _ = io.Copy(bridge, remote); finished <- struct{}{} }()
		go func() { _, _ = io.Copy(remote, bridge); finished <- struct{}{} }()
		ticker := time.NewTicker(3 * time.Second)
		defer ticker.Stop()
		nextPing := time.Now().Add(18 * time.Second)
	watch:
		for {
			select {
			case <-conn.done:
				break watch
			case <-finished:
				break watch
			case now := <-ticker.C:
				h.mu.Lock()
				live := h.hosts[id]
				allowed := h.consent[id] == binding && live.registration.ControlService == record.registration.ControlService && binding.allows(live)
				h.mu.Unlock()
				if !allowed {
					break watch
				}
				if !now.Before(nextPing) {
					if err := ws.WriteControl(websocket.PingMessage, nil, now.Add(2*time.Second)); err != nil {
						break watch
					}
					nextPing = now.Add(18 * time.Second)
				}
			}
		}
		conn.Close()
		bridge.Close()
		remote.Close()
		h.mu.Lock()
		delete(binding.streams, conn)
		for i, x := range binding.idle {
			if x == conn {
				binding.idle = append(binding.idle[:i], binding.idle[i+1:]...)
				break
			}
		}
		h.mu.Unlock()
	default:
		h.mu.Unlock()
		http.NotFound(w, req)
	}
}

func (h *hostRegistry) proxyConsent(w http.ResponseWriter, req *http.Request, id, path string, current hostRecord, catalog *runtimeCatalog) bool {
	h.mu.Lock()
	live := h.hosts[id]
	binding := h.consent[id]
	if binding.matches(live) && binding.updatingUntil.After(time.Now()) {
		h.mu.Unlock()
		writeFailure(w, http.StatusServiceUnavailable, "desktop_restarting")
		return true
	}
	if !binding.ready(live) || live.registration.ControlService != current.registration.ControlService {
		h.mu.Unlock()
		// The consent feature is optional. A missing private transport must
		// not block the ordinary desktop or its protected-desktop wait state.
		return false
	}
	if req.Method != http.MethodGet || req.Header.Get("Sec-Fetch-Site") == "cross-site" {
		h.mu.Unlock()
		writeFailure(w, http.StatusForbidden, "invalid_desktop_origin")
		return true
	}
	if len(binding.idle) == 0 {
		h.mu.Unlock()
		writeFailure(w, http.StatusServiceUnavailable, "consent_unavailable")
		return true
	}
	switch path {
	case "", "index.html", "app.js", "style.css", "ws", "cursor", "audio", "clipboard", "files", "upload", "desktops", "video-worker.js", "audio-worker.js", "audio-worklet.js":
	default:
		h.mu.Unlock()
		http.NotFound(w, req)
		return true
	}
	stream := binding.idle[0]
	binding.idle = binding.idle[1:]
	stream.viewer = path == "ws"
	h.mu.Unlock()
	defer close(stream.done)
	defer stream.Close()
	transport := &http.Transport{DisableKeepAlives: true, ResponseHeaderTimeout: 20 * time.Second}
	defer transport.CloseIdleConnections()
	used := false
	transport.DialContext = func(_ context.Context, _, _ string) (net.Conn, error) {
		if used {
			return nil, errors.New("consent connection already used")
		}
		used = true
		return stream, nil
	}
	proxy := &httputil.ReverseProxy{Director: func(out *http.Request) {
		out.URL.Scheme = "http"
		out.URL.Host = "windows-console"
		out.URL.Path = "/" + path
		out.URL.RawPath = ""
		out.Host = req.Host
		for key := range out.Header {
			k := strings.ToLower(key)
			if strings.HasPrefix(k, "x-hc-") || strings.HasPrefix(k, "x-lightos-") || k == "cookie" || k == "lzc-auth-token" || k == "lzc-api-auth-token" || k == "lzc_dapi_auth_token" {
				out.Header.Del(key)
			}
		}
		query := out.URL.Query()
		query.Del("lzc_dapi_auth_token")
		out.URL.RawQuery = query.Encode()
		out.SetBasicAuth("lightos", stream.password)
		if path == "" || path == "index.html" {
			out.Header.Del("Accept-Encoding")
		}
	}, Transport: transport, FlushInterval: -1, ModifyResponse: func(response *http.Response) error {
		response.Header.Set("Cache-Control", "no-store")
		if path == "" || path == "index.html" {
			version := ""
			if catalog != nil && live.registration.Agent["target"] == "win32-x64" {
				// The authenticated v1 relay, unlike ordinary PC registrations,
				// has its own stable viewer contract across runtime versions.
				version = catalog.Version
			}
			return decorateViewer(response, live.owner, live.registration.displayName(), false, true, version)
		}
		return nil
	}, ErrorHandler: func(w http.ResponseWriter, _ *http.Request, _ error) {
		writeFailure(w, http.StatusBadGateway, "consent_unavailable")
	}}
	proxy.ServeHTTP(w, req)
	return true
}
