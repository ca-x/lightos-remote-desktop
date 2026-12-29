package main

import (
	"archive/tar"
	"compress/gzip"
	"encoding/base64"
	"io"
	"net/http"
	"os"
	"path/filepath"
	"strconv"
	"time"
)

const serviceRevisionHeader = "X-LightOS-Service-Revision"

type windowsServiceBuild struct {
	Revision  uint8  `json:"revision"`
	Signature string `json:"signature"`
}

func (b *windowsServiceBuild) version() string {
	return strconv.Itoa(int(b.Revision))
}

// Called with the registry locked, only for the enrolled SYSTEM peer.
// Follow the user's PC runtime update. Never interrupt an active viewer or
// upgrade a disabled, removed, differently signed or mismatched installation.
func (s *server) serviceUpdate(w http.ResponseWriter, r *http.Request, id string, record hostRecord, binding *consentBinding) {
	h := s.hosts
	build := s.runtimes.WindowsService
	artifact := s.runtimes.Targets["win32-x64"]
	agent := record.registration.Agent
	revision, err := strconv.ParseUint(r.Header.Get(serviceRevisionHeader), 10, 8)
	if build == nil || err != nil || revision < 20 || revision >= uint64(build.Revision) ||
		agent["target"] != artifact.Target || agent["version"] != artifact.Version || agent["binary_sha256"] != artifact.SHA256 ||
		len(binding.idle) == 0 || len(binding.idle) != len(binding.streams) || binding.retryUpdateAfter.After(time.Now()) ||
		h.windowsLockPending(id, record) || h.powerJobs[id] != nil {
		h.mu.Unlock()
		w.WriteHeader(http.StatusNoContent)
		return
	}
	// Check idleness again after the device has downloaded and verified the
	// signed image. Reserve only the restart interval, not the download.
	if r.Method == http.MethodPost && r.Header.Get("X-LightOS-Service-Target") == build.version() {
		binding.updatingUntil = time.Now().Add(30 * time.Second)
		// A rollback reconnects the previous service. Avoid a restart loop
		// on this release even if that host repeatedly comes back online.
		binding.retryUpdateAfter = time.Now().Add(6 * time.Hour)
		h.mu.Unlock()
		w.WriteHeader(http.StatusAccepted)
		return
	}
	h.mu.Unlock()
	if r.Method != http.MethodGet {
		w.WriteHeader(http.StatusMethodNotAllowed)
		return
	}
	sig, err := base64.StdEncoding.DecodeString(build.Signature)
	if err != nil || len(sig) != 64 {
		w.WriteHeader(http.StatusServiceUnavailable)
		return
	}
	file, err := os.Open(filepath.Join(s.runtimes.directory, "win32-x64.tar.gz"))
	if err != nil {
		w.WriteHeader(http.StatusServiceUnavailable)
		return
	}
	defer file.Close()
	gz, err := gzip.NewReader(file)
	if err != nil {
		w.WriteHeader(http.StatusServiceUnavailable)
		return
	}
	defer gz.Close()
	archive := tar.NewReader(io.LimitReader(gz, 128<<20))
	for {
		entry, err := archive.Next()
		if err != nil {
			w.WriteHeader(http.StatusServiceUnavailable)
			return
		}
		if entry.Name != artifact.Binary || !entry.FileInfo().Mode().IsRegular() {
			continue
		}
		if entry.Size <= 0 || entry.Size > 64<<20 {
			w.WriteHeader(http.StatusServiceUnavailable)
			return
		}
		w.Header().Set("Content-Type", "application/octet-stream")
		w.Header().Set("Content-Length", strconv.FormatInt(65+entry.Size, 10))
		if _, err := w.Write(append([]byte{build.Revision}, sig...)); err == nil {
			_, _ = io.CopyN(w, archive, entry.Size)
		}
		return
	}
}
