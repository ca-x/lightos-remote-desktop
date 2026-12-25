package main

import (
	"bytes"
	"context"
	"encoding/json"
	"errors"
	"log"
	"net"
	"net/http"
	"net/netip"
	"os"
	"path/filepath"
	"time"

	"golang.org/x/net/ipv4"
)

func wolSocket() string { return filepath.Join(storageDirectory(), "wol.sock") }

var wolSenderClient = &http.Client{Transport: &http.Transport{
	DisableKeepAlives: true,
	DialContext: func(ctx context.Context, _, _ string) (net.Conn, error) {
		return (&net.Dialer{}).DialContext(ctx, "unix", wolSocket())
	},
}}

func requestWoLSender(ctx context.Context, action string, adapters []wolAdapter) error {
	body, err := json.Marshal(adapters)
	if err != nil {
		return err
	}
	req, err := http.NewRequestWithContext(ctx, http.MethodPost, "http://localhost/"+action, bytes.NewReader(body))
	if err != nil {
		return err
	}
	res, err := wolSenderClient.Do(req)
	if err != nil {
		return err
	}
	defer res.Body.Close()
	if res.StatusCode == http.StatusNoContent {
		return nil
	}
	if res.StatusCode == http.StatusConflict {
		return errWoLLAN
	}
	return errors.New("Wake-on-LAN sender unavailable")
}

var errWoLLAN = errors.New("no matching local network")

type wolLAN struct {
	prefix netip.Prefix
	index  int
}

func wolLANs() []wolLAN {
	interfaces, err := net.Interfaces()
	if err != nil {
		return nil
	}
	var lans []wolLAN
	for _, iface := range interfaces {
		flags := net.FlagUp | net.FlagBroadcast
		if iface.Flags&flags != flags || iface.Flags&(net.FlagLoopback|net.FlagPointToPoint) != 0 {
			continue
		}
		// The box sender runs in the Linux host network namespace. Ignore VPN,
		// container and other software-only interfaces, even with overlapping IPs.
		if _, err := os.Stat(filepath.Join("/sys/class/net", iface.Name, "device")); err != nil {
			continue
		}
		addrs, err := iface.Addrs()
		if err != nil {
			continue
		}
		for _, addr := range addrs {
			p, err := netip.ParsePrefix(addr.String())
			if err == nil && p.Addr().Is4() && p.Addr().IsGlobalUnicast() && p.Bits() >= 8 && p.Bits() <= 30 {
				lans = append(lans, wolLAN{p, iface.Index})
			}
		}
	}
	return lans
}

func wolTargets(adapters []wolAdapter, send bool) bool {
	lans := wolLANs()
	for _, adapter := range adapters {
		if !adapter.valid() {
			continue
		}
		for _, lan := range lans {
			if lan.prefix.Masked() != adapter.LAN.Masked() || lan.prefix.Addr() == adapter.LAN.Addr() {
				continue
			}
			if !send {
				return true
			}
			var packet [102]byte
			for i := range 6 {
				packet[i] = 0xff
			}
			for i := 6; i < len(packet); i += 6 {
				copy(packet[i:i+6], adapter.mac())
			}
			conn, err := net.ListenUDP("udp4", net.UDPAddrFromAddrPort(netip.AddrPortFrom(lan.prefix.Addr(), 0)))
			if err != nil {
				continue
			}
			_ = conn.SetWriteDeadline(time.Now().Add(75 * time.Millisecond))
			// Pin the egress interface even if a VPN or a second NIC advertises
			// the same route. The kernel still handles Ethernet broadcast.
			control := &ipv4.ControlMessage{IfIndex: lan.index, Src: net.IP(lan.prefix.Addr().AsSlice())}
			_, err = ipv4.NewPacketConn(conn).WriteTo(packet[:], control, net.UDPAddrFromAddrPort(netip.AddrPortFrom(wolBroadcast(lan.prefix), 9)))
			conn.Close()
			if err == nil {
				return true
			}
		}
	}
	return false
}

// A host-network sidecar is needed for LAN broadcast. It exposes no IP listener,
// accepts only bounded, structured targets, and derives broadcast addresses itself.
func runWoLSender() error {
	if err := os.MkdirAll(storageDirectory(), 0700); err != nil {
		return err
	}
	path := wolSocket()
	if info, err := os.Lstat(path); err == nil && info.Mode()&os.ModeSocket != 0 {
		conn, err := net.DialTimeout("unix", path, 100*time.Millisecond)
		if err == nil {
			conn.Close()
			return errors.New("Wake-on-LAN sender already running")
		}
		if err := os.Remove(path); err != nil {
			return err
		}
	}
	listener, err := net.Listen("unix", path)
	if err != nil {
		return err
	}
	defer listener.Close()
	if err := os.Chmod(path, 0600); err != nil {
		return err
	}
	handler := http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		if r.Method != http.MethodPost || r.URL.Path != "/probe" && r.URL.Path != "/wake" {
			w.WriteHeader(http.StatusNotFound)
			return
		}
		var adapters []wolAdapter
		if json.NewDecoder(http.MaxBytesReader(w, r.Body, 2048)).Decode(&adapters) != nil || len(adapters) == 0 || len(adapters) > 8 {
			w.WriteHeader(http.StatusBadRequest)
			return
		}
		if wolTargets(adapters, r.URL.Path == "/wake") {
			w.WriteHeader(http.StatusNoContent)
		} else {
			w.WriteHeader(http.StatusConflict)
		}
	})
	return (&http.Server{Handler: handler, ReadTimeout: time.Second, WriteTimeout: time.Second, ErrorLog: log.Default()}).Serve(listener)
}
