package main

// The formats of FORMAT.md, written from that text alone.

import (
	"bytes"
	"crypto/ed25519"
	"crypto/hkdf"
	"crypto/hpke"
	"crypto/rand"
	"crypto/sha256"
	"encoding/binary"
	"errors"
	"fmt"
	"slices"

	"golang.org/x/crypto/chacha20poly1305"
)

// Section 1

func label(name string, parts ...[]byte) []byte {
	return append(append([]byte(name), 0), bytes.Join(parts, nil)...)
}
func sha(data []byte) []byte {
	sum := sha256.Sum256(data)
	return sum[:]
}
func h(name string, data []byte) []byte { return sha(label(name, data)) }
func kdf(secret, salt, info []byte) ([]byte, error) {
	return hkdf.Key(sha256.New, secret, salt, string(info), 32)
}
func u32be(n uint32) []byte { return binary.BigEndian.AppendUint32(nil, n) }
func u64be(n uint64) []byte { return binary.BigEndian.AppendUint64(nil, n) }

func encryptWith(key, nonce, plain, aad []byte) ([]byte, error) {
	cipher, err := chacha20poly1305.NewX(key)
	if err != nil {
		return nil, err
	}
	return cipher.Seal(slices.Clone(nonce), nonce, plain, aad), nil
}
func encrypt(key, plain, aad []byte) ([]byte, error) { return encryptWith(key, random(24), plain, aad) }
func decrypt(key, data, aad []byte) ([]byte, error) {
	cipher, err := chacha20poly1305.NewX(key)
	if err != nil {
		return nil, err
	}
	if len(data) < 24 {
		return nil, errors.New("too short")
	}
	return cipher.Open(nil, data[:24], data[24:], aad)
}
func random(n int) []byte {
	out := make([]byte, n)
	rand.Read(out) // never fails
	return out
}

// CBOR, as much as the formats need. A value is a uint64, []byte, string, bool, list or nil.

type list = []any

func head(major byte, n uint64) []byte {
	m := major << 5
	switch {
	case n < 24:
		return []byte{m | byte(n)}
	case n < 1<<8:
		return []byte{m | 24, byte(n)}
	case n < 1<<16:
		return binary.BigEndian.AppendUint16([]byte{m | 25}, uint16(n))
	case n < 1<<32:
		return binary.BigEndian.AppendUint32([]byte{m | 26}, uint32(n))
	}
	return binary.BigEndian.AppendUint64([]byte{m | 27}, n)
}
func cbor(value any) []byte {
	switch v := value.(type) {
	case uint64:
		return head(0, v)
	case []byte:
		return append(head(2, uint64(len(v))), v...)
	case string:
		return append(head(3, uint64(len(v))), v...)
	case list:
		out := head(4, uint64(len(v)))
		for _, item := range v {
			out = append(out, cbor(item)...)
		}
		return out
	case bool:
		if v {
			return []byte{0xf5}
		}
		return []byte{0xf4}
	case nil:
		return []byte{0xf6}
	}
	panic(fmt.Sprintf("no CBOR for %T", value))
}

// Reads a list and accepts only the form that `cbor` writes.
func readList(data []byte) (list, error) {
	value, rest, err := read(data)
	if err != nil {
		return nil, err
	}
	out, ok := value.(list)
	if !ok || len(rest) != 0 || !bytes.Equal(cbor(value), data) {
		return nil, errors.New("not a list in the deterministic form")
	}
	return out, nil
}
func read(data []byte) (any, []byte, error) {
	short := errors.New("CBOR ends too early")
	if len(data) == 0 {
		return nil, nil, short
	}
	major, n, rest := data[0]>>5, uint64(data[0]&31), data[1:]
	if major == 7 {
		switch n {
		case 20, 21:
			return n == 21, rest, nil
		case 22:
			return nil, rest, nil
		}
		return nil, nil, errors.New("unexpected CBOR")
	}
	if n > 27 {
		return nil, nil, errors.New("unexpected CBOR")
	}
	if n >= 24 {
		size := 1 << (n - 24)
		if len(rest) < size {
			return nil, nil, short
		}
		n = 0
		for _, b := range rest[:size] {
			n = n<<8 | uint64(b)
		}
		rest = rest[size:]
	}
	if major != 0 && n > uint64(len(rest)) {
		return nil, nil, short
	}
	switch major {
	case 0:
		return n, rest, nil
	case 2:
		return slices.Clone(rest[:n]), rest[n:], nil
	case 3:
		return string(rest[:n]), rest[n:], nil
	case 4:
		out := list{}
		for range n {
			item, after, err := read(rest)
			if err != nil {
				return nil, nil, err
			}
			out, rest = append(out, item), after
		}
		return out, rest, nil
	}
	return nil, nil, errors.New("unexpected CBOR")
}

// Section 2

func kemKey(seed []byte) (hpke.PrivateKey, error) { return hpke.MLKEM768X25519().NewPrivateKey(seed) }

type unlocker struct {
	kem  hpke.PrivateKey
	sign ed25519.PrivateKey
}

func newUnlocker(secret []byte) (unlocker, error) {
	kem, err1 := kdf(secret, nil, []byte("hl/v1/unlocker/kem"))
	sign, err2 := kdf(secret, nil, []byte("hl/v1/unlocker/sign"))
	if err := errors.Join(err1, err2); err != nil {
		return unlocker{}, err
	}
	key, err := kemKey(kem)
	return unlocker{key, ed25519.NewKeyFromSeed(sign)}, err
}
func accountKEM(accountKey []byte) (hpke.PrivateKey, error) {
	seed, err := kdf(accountKey, nil, []byte("hl/v1/account/kem"))
	if err != nil {
		return nil, err
	}
	return kemKey(seed)
}
func collectionKey(vaultKey, vault []byte, name string, epoch uint32) ([]byte, error) {
	return kdf(vaultKey, vault, label("hl/v1/collection", []byte(name), []byte{0}, u32be(epoch)))
}
func keyID(collectionKey []byte) []byte { return h("hl/v1/key-id", collectionKey) }

// What a key is sealed for: `info`, and the beginning of `aad`.
type purpose struct {
	info  string
	parts list
}

func forUnlocker(epoch uint64) purpose { return purpose{"hl/v1/seal/account-key", list{epoch}} }
func forAccount(vault []byte, epoch uint64) purpose {
	return purpose{"hl/v1/seal/vault-key", list{vault, epoch}}
}
func forApp(vault []byte, epoch uint64, collection string) purpose {
	return purpose{"hl/v1/seal/app-key", list{vault, epoch, collection}}
}
func (p purpose) aad(to hpke.PublicKey) []byte {
	return cbor(append(slices.Clone(p.parts), sha(to.Bytes())))
}
func seal(to hpke.PublicKey, p purpose, key []byte) ([]byte, error) {
	enc, sender, err := hpke.NewSender(to, hpke.HKDFSHA256(), hpke.ChaCha20Poly1305(), []byte(p.info))
	if err != nil {
		return nil, err
	}
	sealed, err := sender.Seal(p.aad(to), key)
	return append(enc, sealed...), err
}
func open(key hpke.PrivateKey, p purpose, sealed []byte) ([]byte, error) {
	if len(sealed) != 1168 {
		return nil, errors.New("a sealed key has 1168 bytes")
	}
	r, err := hpke.NewRecipient(sealed[:1120], key, hpke.HKDFSHA256(), hpke.ChaCha20Poly1305(), []byte(p.info))
	if err != nil {
		return nil, err
	}
	return r.Open(p.aad(key.PublicKey()), sealed[1120:])
}

func chainAAD(id []byte, epoch uint64) []byte { return cbor(list{id, epoch}) }

// Section 3

type entry struct{ header, signature, body []byte }

func pad(event []byte) ([]byte, error) {
	for _, size := range []int{512, 2048, 8192} {
		if len(event) < size {
			return append(append(slices.Clone(event), 0x80), make([]byte, size-len(event)-1)...), nil
		}
	}
	return nil, errors.New("too large")
}
func unpad(padded []byte) ([]byte, error) {
	end := len(padded) - 1
	for end >= 0 && padded[end] == 0 {
		end--
	}
	if end < 0 || padded[end] != 0x80 {
		return nil, errors.New("wrong padding")
	}
	if again, err := pad(padded[:end]); err != nil || len(again) != len(padded) {
		return nil, errors.New("not the smallest size")
	}
	return padded[:end], nil
}
func sealEntry(log []byte, seq uint64, prev, key []byte, sign ed25519.PrivateKey, event, nonce []byte) (entry, error) {
	fields := list{uint64(1), log, seq, prev, keyID(key)}
	padded, err := pad(event)
	if err != nil {
		return entry{}, err
	}
	body, err := encryptWith(key, nonce, padded, label("hl/v1/body", cbor(fields)))
	if err != nil {
		return entry{}, err
	}
	header := cbor(append(fields, h("hl/v1/body-hash", body)))
	return entry{header, ed25519.Sign(sign, label("hl/v1/entry", header)), body}, nil
}

// The checks that need no log: shape, signature, body hash, key ID, decryption, padding.
func openEntry(e entry, key []byte, signer ed25519.PublicKey) ([]byte, error) {
	fields, err := readList(e.header)
	if err != nil {
		return nil, err
	}
	if len(fields) != 6 || fields[0] != uint64(1) {
		return nil, errors.New("not a header of version 1")
	}
	id, _ := fields[4].([]byte)
	hash, _ := fields[5].([]byte)
	switch {
	case !ed25519.Verify(signer, label("hl/v1/entry", e.header), e.signature):
		return nil, errors.New("wrong signature")
	case !bytes.Equal(hash, h("hl/v1/body-hash", e.body)):
		return nil, errors.New("another body")
	case !bytes.Equal(id, keyID(key)):
		return nil, errors.New("another key")
	}
	padded, err := decrypt(key, e.body, label("hl/v1/body", cbor(fields[:5])))
	if err != nil {
		return nil, err
	}
	return unpad(padded)
}

// Section 5

const chunkSize = 65536

func fileNonce(prefix []byte, index int, last bool) []byte {
	end := byte(0)
	if last {
		end = 1
	}
	return append(append(slices.Clone(prefix), u32be(uint32(index))...), end)
}
func sealFile(key, plain []byte) ([]byte, error) {
	cipher, err := chacha20poly1305.NewX(key)
	if err != nil {
		return nil, err
	}
	prefix := random(19)
	out := slices.Clone(prefix)
	count := max(1, (len(plain)+chunkSize-1)/chunkSize)
	padded := append(slices.Clone(plain), make([]byte, count*chunkSize-len(plain))...)
	for i := range count {
		out = cipher.Seal(out, fileNonce(prefix, i, i+1 == count), padded[i*chunkSize:(i+1)*chunkSize], nil)
	}
	return out, nil
}
func openFile(key, blob []byte, size int, hash []byte) ([]byte, error) {
	cipher, err := chacha20poly1305.NewX(key)
	if err != nil {
		return nil, err
	}
	const sealed = chunkSize + 16
	count := max(1, (size+chunkSize-1)/chunkSize)
	if size < 0 || len(blob) != 19+count*sealed {
		return nil, errors.New("wrong length")
	}
	var out []byte
	for i := range count {
		out, err = cipher.Open(out, fileNonce(blob[:19], i, i+1 == count), blob[19+i*sealed:19+(i+1)*sealed], nil)
		if err != nil {
			return nil, err
		}
	}
	for _, b := range out[size:] {
		if b != 0 {
			return nil, errors.New("wrong padding")
		}
	}
	if !bytes.Equal(sha(out[:size]), hash) {
		return nil, errors.New("another file")
	}
	return out[:size], nil
}
