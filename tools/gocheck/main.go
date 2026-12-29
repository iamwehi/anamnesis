// Gocheck is a second implementation of the formats in FORMAT.md, in another language and with other libraries.
// It opens what the Rust code sealed, and the Rust code opens what it sealed. `run.sh` does both.
//
//	gocheck open < FILE    opens everything in a file that `cargo run --example gocheck seal` wrote
//	gocheck seal > FILE    writes such a file
package main

import (
	"bytes"
	"crypto/ed25519"
	"encoding/base64"
	"encoding/hex"
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"os"
	"strings"
)

// Hex is how bytes are written in JSON.
type Hex []byte

func (b Hex) MarshalJSON() ([]byte, error) { return json.Marshal(hex.EncodeToString(b)) }
func (b *Hex) UnmarshalJSON(data []byte) error {
	var text string
	if err := json.Unmarshal(data, &text); err != nil {
		return err
	}
	out, err := hex.DecodeString(text)
	*b = out
	return err
}

// Exchange has secrets made for one run, what was sealed with them, and so what must come out.
type Exchange struct {
	UnlockerSecret Hex    `json:"unlocker_secret"`
	AccountKey     Hex    `json:"account_key"`
	VaultKey       Hex    `json:"vault_key"`
	OldVaultKey    Hex    `json:"old_vault_key"`
	Vault          Hex    `json:"vault"`
	Epoch          uint32 `json:"epoch"`
	Collection     string `json:"collection"`

	SealedAccountKey    Hex `json:"sealed_account_key"`
	SealedVaultKey      Hex `json:"sealed_vault_key"`
	SealedCollectionKey Hex `json:"sealed_collection_key"`
	Chain               Hex `json:"chain"`

	Event     Hex `json:"event"`
	Header    Hex `json:"header"`
	Signature Hex `json:"signature"`
	Body      Hex `json:"body"`

	File    Hex `json:"file"`
	FileKey Hex `json:"file_key"`
	Blob    Hex `json:"blob"`

	Link string `json:"link"`
}

func (x *Exchange) open() error {
	u, err := newUnlocker(x.UnlockerSecret)
	if err != nil {
		return err
	}
	account, err := accountKEM(x.AccountKey)
	if err != nil {
		return err
	}
	collection, err := collectionKey(x.VaultKey, x.Vault, x.Collection, x.Epoch)
	if err != nil {
		return err
	}
	chain, err := kdf(x.VaultKey, x.Vault, []byte("hl/v1/vault/chain"))
	if err != nil {
		return err
	}
	epoch := uint64(x.Epoch)
	sign := u.sign.Public().(ed25519.PublicKey)
	check := func(name string, want []byte, get func() ([]byte, error)) error {
		got, err := get()
		if err == nil && !bytes.Equal(got, want) {
			err = errors.New("something else came out")
		}
		if err != nil {
			return fmt.Errorf("%s: %w", name, err)
		}
		return nil
	}
	return errors.Join(
		check("account key", x.AccountKey, func() ([]byte, error) { return open(u.kem, forUnlocker(epoch), x.SealedAccountKey) }),
		check("vault key", x.VaultKey, func() ([]byte, error) { return open(account, forAccount(x.Vault, epoch), x.SealedVaultKey) }),
		check("collection key", collection, func() ([]byte, error) {
			return open(u.kem, forApp(x.Vault, epoch, x.Collection), x.SealedCollectionKey)
		}),
		check("chain", x.OldVaultKey, func() ([]byte, error) { return decrypt(chain, x.Chain, chainAAD(x.Vault, epoch)) }),
		check("entry", x.Event, func() ([]byte, error) { return openEntry(entry{x.Header, x.Signature, x.Body}, collection, sign) }),
		check("file", x.File, func() ([]byte, error) { return openFile(x.FileKey, x.Blob, len(x.File), sha(x.File)) }),
		check("link", sign, func() ([]byte, error) { return signerOfLink(x.Link, u.kem.PublicKey().Bytes()) }),
	)
}

const linkStart = "anamnesis://connect/"

func signerOfLink(link string, kem []byte) ([]byte, error) {
	text, ok := strings.CutPrefix(link, linkStart)
	if !ok {
		return nil, errors.New("not a link")
	}
	data, err := base64.RawURLEncoding.Strict().DecodeString(text)
	if err != nil {
		return nil, err
	}
	fields, err := readList(data)
	if err != nil {
		return nil, err
	}
	if len(fields) != 7 || fields[0] != uint64(1) {
		return nil, errors.New("not version 1")
	}
	sign, _ := fields[3].([]byte)
	if pk, _ := fields[4].([]byte); !bytes.Equal(pk, kem) {
		return nil, errors.New("another key")
	}
	return sign, nil
}

func sealed() (*Exchange, error) {
	x := &Exchange{
		UnlockerSecret: random(32), AccountKey: random(32), VaultKey: random(32), OldVaultKey: random(32),
		Vault: random(16), Epoch: 2, Collection: "symptoms",
		// A list is not an event, but the entry does not care.
		Event: cbor(list{"Grüße aus Go", uint64(1) << 40}), File: random(70000), FileKey: random(32),
	}
	u, err := newUnlocker(x.UnlockerSecret)
	if err != nil {
		return nil, err
	}
	account, err := accountKEM(x.AccountKey)
	if err != nil {
		return nil, err
	}
	collection, err := collectionKey(x.VaultKey, x.Vault, x.Collection, x.Epoch)
	if err != nil {
		return nil, err
	}
	chain, err := kdf(x.VaultKey, x.Vault, []byte("hl/v1/vault/chain"))
	if err != nil {
		return nil, err
	}
	epoch := uint64(x.Epoch)
	kem := u.kem.PublicKey()
	var errs [6]error
	x.SealedAccountKey, errs[0] = seal(kem, forUnlocker(epoch), x.AccountKey)
	x.SealedVaultKey, errs[1] = seal(account.PublicKey(), forAccount(x.Vault, epoch), x.VaultKey)
	x.SealedCollectionKey, errs[2] = seal(kem, forApp(x.Vault, epoch, x.Collection), collection)
	x.Chain, errs[3] = encrypt(chain, x.OldVaultKey, chainAAD(x.Vault, epoch))
	e, err := sealEntry(random(16), 7, random(32), collection, u.sign, x.Event, random(24))
	errs[4] = err
	x.Header, x.Signature, x.Body = e.header, e.signature, e.body
	x.Blob, errs[5] = sealFile(x.FileKey, x.File)
	link := cbor(list{uint64(1), "Go check", "https://example.org", []byte(u.sign.Public().(ed25519.PublicKey)), kem.Bytes(),
		list{"notes", "symptoms"}, true})
	x.Link = linkStart + base64.RawURLEncoding.EncodeToString(link)
	return x, errors.Join(errs[:]...)
}

func run() error {
	if len(os.Args) != 2 {
		return errors.New("usage: gocheck open | seal")
	}
	switch os.Args[1] {
	case "seal":
		x, err := sealed()
		if err != nil {
			return err
		}
		return json.NewEncoder(os.Stdout).Encode(x)
	case "open":
		data, err := io.ReadAll(os.Stdin)
		if err != nil {
			return err
		}
		x := new(Exchange)
		if err := json.Unmarshal(data, x); err != nil {
			return err
		}
		if err := x.open(); err != nil {
			return err
		}
		fmt.Println("Go opened everything")
		return nil
	}
	return errors.New("usage: gocheck open | seal")
}

func main() {
	if err := run(); err != nil {
		fmt.Fprintln(os.Stderr, err)
		os.Exit(1)
	}
}
