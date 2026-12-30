package main

import (
	"bytes"
	"crypto/ed25519"
	"encoding/hex"
	"encoding/json"
	"os"
	"strings"
	"testing"
)

type vectors struct {
	Inputs struct {
		AccountKey     Hex    `json:"account_key"`
		Collection     string `json:"collection"`
		LogID          Hex    `json:"log_id"`
		Nonce          Hex    `json:"nonce"`
		Prev           Hex    `json:"prev"`
		Seq            uint64 `json:"seq"`
		UnlockerSecret Hex    `json:"unlocker_secret"`
		VaultEpoch     uint32 `json:"vault_epoch"`
		VaultID        Hex    `json:"vault_id"`
		VaultKey       Hex    `json:"vault_key"`
	}
	Derived map[string]Hex
	Entry   struct {
		BodyHash   Hex `json:"body_hash"`
		BodyLen    int `json:"body_len"`
		EventCBOR  Hex `json:"event_cbor"`
		HeaderCBOR Hex `json:"header_cbor"`
		HeaderHash Hex `json:"header_hash"`
		PaddedLen  int `json:"padded_len"`
		Signature  Hex
	}
	Sealed struct {
		AAD      Hex
		EncAndCt Hex `json:"enc_and_ct"`
		Info     string
	} `json:"sealed_vault_key"`
	Extra struct {
		AccountChainKey Hex `json:"account_chain_key"`
		VaultChainKey   Hex `json:"vault_chain_key"`
		PRFSalt         Hex `json:"prf_salt"`
		Pairing         struct {
			Secret, Key Hex
			ID          Hex `json:"pairing_id"`
		}
		Request struct {
			Method, Path string
			Body, Nonce  Hex
			Time         uint64
			Signature    Hex
		}
		Timer struct {
			Slot        string
			TimerID     Hex `json:"timer_id"`
			CancelToken Hex `json:"cancel_token"`
		}
	}
}

func must[T any](t *testing.T) func(T, error) T {
	return func(v T, err error) T {
		t.Helper()
		if err != nil {
			t.Fatal(err)
		}
		return v
	}
}

func TestVectors(t *testing.T) {
	var v vectors
	if err := json.Unmarshal(must[[]byte](t)(os.ReadFile("../../tests-data/vectors.json")), &v); err != nil {
		t.Fatal(err)
	}
	count := 0
	same := func(name string, got, want []byte) {
		t.Helper()
		count++
		if len(want) == 0 || !bytes.Equal(got, want) {
			t.Errorf("%s: %x, not %x", name, got, want)
		}
	}
	derive := func(secret, salt []byte, info []byte) []byte {
		t.Helper()
		return must[[]byte](t)(kdf(secret, salt, info))
	}
	in, d := v.Inputs, v.Derived

	same("unlocker KEM seed", derive(in.UnlockerSecret, nil, []byte("hl/v1/unlocker/kem")), d["unlocker_kem_seed"])
	same("unlocker signing seed", derive(in.UnlockerSecret, nil, []byte("hl/v1/unlocker/sign")), d["unlocker_sign_seed"])
	same("account KEM seed", derive(in.AccountKey, nil, []byte("hl/v1/account/kem")), d["account_kem_seed"])
	u := must[unlocker](t)(newUnlocker(in.UnlockerSecret))
	signer := u.sign.Public().(ed25519.PublicKey)
	same("unlocker signing key", signer, d["unlocker_sign_public"])
	same("unlocker KEM key", sha(u.kem.PublicKey().Bytes()), d["unlocker_kem_public_sha256"])
	account, err := accountKEM(in.AccountKey)
	if err != nil {
		t.Fatal(err)
	}
	same("account KEM key", sha(account.PublicKey().Bytes()), d["account_kem_public_sha256"])
	key := must[[]byte](t)(collectionKey(in.VaultKey, in.VaultID, in.Collection, in.VaultEpoch))
	same("collection key", key, d["collection_key"])
	same("key ID", keyID(key), d["key_id"])

	e := must[entry](t)(sealEntry(in.LogID, in.Seq, in.Prev, key, u.sign, v.Entry.EventCBOR, in.Nonce))
	same("header", e.header, v.Entry.HeaderCBOR)
	same("signature", e.signature, v.Entry.Signature)
	same("header hash", h("hl/v1/header", e.header), v.Entry.HeaderHash)
	same("body hash", h("hl/v1/body-hash", e.body), v.Entry.BodyHash)
	if padded := must[[]byte](t)(pad(v.Entry.EventCBOR)); len(padded) != v.Entry.PaddedLen || len(e.body) != v.Entry.BodyLen {
		t.Errorf("sizes %d and %d", len(padded), len(e.body))
	}
	same("event", must[[]byte](t)(openEntry(e, key, signer)), v.Entry.EventCBOR)

	p := forAccount(in.VaultID, uint64(in.VaultEpoch))
	same("info", []byte(p.info), []byte(v.Sealed.Info))
	same("aad", p.aad(account.PublicKey()), v.Sealed.AAD)
	same("vault key", must[[]byte](t)(open(account, p, v.Sealed.EncAndCt)), in.VaultKey)

	x := v.Extra
	same("account chain key", derive(in.AccountKey, nil, []byte("hl/v1/account/chain")), x.AccountChainKey)
	same("vault chain key", derive(in.VaultKey, in.VaultID, []byte("hl/v1/vault/chain")), x.VaultChainKey)
	same("PRF input", sha([]byte("hl/v1/prf")), x.PRFSalt)
	same("pairing key", derive(x.Pairing.Secret, x.Pairing.ID, []byte("hl/v1/pairing")), x.Pairing.Key)
	slot := []byte(x.Timer.Slot)
	same("timer ID", derive(in.VaultKey, in.VaultID, label("hl/v1/timer", slot))[:16], x.Timer.TimerID)
	same("cancel token", derive(in.VaultKey, in.VaultID, label("hl/v1/timer-cancel", slot)), x.Timer.CancelToken)
	r := x.Request
	message := label("hl/v1/request", []byte(r.Method), []byte{0}, []byte(r.Path), []byte{0}, sha(r.Body), u64be(r.Time), r.Nonce)
	same("request", ed25519.Sign(u.sign, message), r.Signature)
	if count != 23 {
		t.Errorf("%d values compared", count)
	}
}

func TestSealAndOpen(t *testing.T) {
	x := must[*Exchange](t)(sealed())
	if err := x.open(); err != nil {
		t.Fatal(err)
	}
	// Whatever is changed is noticed.
	fields := map[string]Hex{
		"account key": x.SealedAccountKey, "vault key": x.SealedVaultKey, "collection key": x.SealedCollectionKey, "chain": x.Chain,
		"header": x.Header, "signature": x.Signature, "body": x.Body, "blob": x.Blob,
	}
	for name, field := range fields {
		for _, at := range []int{0, len(field) / 2, len(field) - 1} {
			field[at] ^= 1
			if x.open() == nil {
				t.Errorf("a change in %s at %d is not noticed", name, at)
			}
			field[at] ^= 1
		}
	}
}

func TestLink(t *testing.T) {
	link := strings.TrimSpace(string(must[[]byte](t)(os.ReadFile("../../tests-data/app-link.txt"))))
	u := must[unlocker](t)(newUnlocker(bytes.Repeat([]byte{7}, 32)))
	sign := must[[]byte](t)(signerOfLink(link, u.kem.PublicKey().Bytes()))
	if !bytes.Equal(sign, u.sign.Public().(ed25519.PublicKey)) {
		t.Error("another key: " + hex.EncodeToString(sign))
	}
}
