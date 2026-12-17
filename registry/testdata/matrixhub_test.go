// Loaded through go test -overlay into MatrixHub's hf test package.
// Use the upstream setup for creating real Git commits, then exercise the
// upstream HF reader with local LFS enabled, as in its API server.
package hf

import (
	"bytes"
	"crypto/sha256"
	"encoding/binary"
	"fmt"
	"io"
	"net/http"
	"net/http/httptest"
	"os"
	"strings"
	"testing"
	"time"

	"github.com/matrixhub-ai/hfd/pkg/lfs"
	"github.com/matrixhub-ai/hfd/pkg/storage"
)

func TestArsenalBridge(t *testing.T) {
	s, root := setupTestServer(t)
	send := func(route, mime, body string) {
		t.Helper()
		r, e := http.Post(s.URL+route, mime, strings.NewReader(body))
		if e != nil {
			t.Fatal(e)
		}
		defer r.Body.Close()
		b, _ := io.ReadAll(r.Body)
		if r.StatusCode >= 300 {
			t.Fatal(string(b))
		}
	}
	send("/api/repos/create", "application/json", `{"type":"model","name":"tiny","organization":"test-user"}`)
	store := storage.NewStorage(storage.WithRootDir(root))
	objects := lfs.NewLocal(store.LFSDir())
	header := []byte(`{"weight":{"dtype":"F32","shape":[2],"data_offsets":[0,8]}}     `)
	payload := make([]byte, len(header)+16)
	binary.LittleEndian.PutUint64(payload, uint64(len(header)))
	copy(payload[8:], header)
	oid := fmt.Sprintf("%x", sha256.Sum256(payload))
	if err := objects.Put(oid, bytes.NewReader(payload), int64(len(payload))); err != nil {
		t.Fatal(err)
	}
	send("/api/models/test-user/tiny/commit/main", "application/x-ndjson", fmt.Sprintf(`{"key":"header","value":{"summary":"Arsenal interoperability test"}}
{"key":"file","value":{"content":"{\"model_type\":\"mini\"}","path":"config.json","encoding":"utf-8"}}
{"key":"file","value":{"content":"# Demo","path":"docs/README.md","encoding":"utf-8"}}
{"key":"lfsFile","value":{"path":"weights.safetensors","algo":"sha256","oid":"%s","size":%d}}
`, oid, len(payload)))
	hub := httptest.NewServer(NewHandler(WithStorage(store), WithLFSStorage(objects)))
	defer hub.Close()
	file := os.Getenv("BRIDGE")
	if err := os.WriteFile(file, []byte(hub.URL), 0600); err != nil {
		t.Fatal(err)
	}
	for i := 0; i < 1800; i++ {
		if _, e := os.Stat(file + ".end"); e == nil {
			return
		}
		time.Sleep(time.Second)
	}
	t.Fatal("Arsenal test did not stop the bridge")
}
