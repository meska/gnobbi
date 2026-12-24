# Changelog

## Non ancora rilasciato

- Linux: l'AppImage non si chiude più all'avvio sui sistemi senza la libreria `libxkbcommon-x11`.
- Aggiunta la gestione degli account da CLI: login, logout, stato, aggiornamento e rotazione della chiave di recupero, con output JSON e codici di uscita per gli script. Vedi la [guida](ACCOUNT_CLI.md).
- Aggiunta la trascrizione dei messaggi vocali, eseguita sul dispositivo: l'audio non viene inviato a nessun servizio esterno. Il modello di riconoscimento si scarica solo dopo il tuo consenso.
- Linux: l'AppImage è costruita su Ubuntu 22.04 (glibc 2.35) e si chiama `Gnobbi-<versione>-<architettura>.AppImage`; non ci sono più varianti separate per la glibc vecchia.
