# Play Console — modulo «Sicurezza dei dati» (Data safety): risposte per posizione e vocali

Bozza preparata il 27/11/2026 per la funzione Posizione (card t_31870216), integrata il 28/11/2026 con la voce Audio per i messaggi vocali Android (card t_baa0e9fa, vocali già su main con f4d7ed06).
**Il modulo su Play Console lo aggiorna Jessica**: questa nota è solo il testo di riferimento.
Da applicare quando la funzione Posizione è su main e pubblicata.

## Posizione esatta

Tipo di dato: **Posizione → Posizione esatta** (Precise location).

- **L'app raccoglie o condivide questi dati?** Sì, raccolti (la posizione esce dal dispositivo quando l'utente la invia). Non condivisi con terze parti.
- **Raccolta facoltativa o obbligatoria?** Facoltativa (Optional): la posizione si legge solo se l'utente sceglie «Posizione» nel menu allegati; il permesso si può negare e il resto dell'app funziona.
- **Scopo (Purpose)**: Funzionalità dell'app (App functionality). Nessun altro scopo.
- **Usata per pubblicità o marketing?** No.
- **Venduta a terzi?** No. La posizione è condivisa SOLO con i destinatari scelti dall'utente (la stanza o la conversazione selezionata) come messaggio Matrix; non è salvata da Meskatech né inviata dall'app a terzi.
- **Elaborazione effimera?** No: il messaggio di posizione resta nella stanza come gli altri messaggi (sull'homeserver scelto dall'utente, cifrato end-to-end nelle stanze cifrate).
- **Crittografia in transito?** Sì (TLS verso l'homeserver; end-to-end nelle stanze cifrate).
- **Cancellazione su richiesta?** Sì: eliminando il messaggio nella stanza o l'account sull'homeserver (come gli altri messaggi).

## Audio → Registrazioni vocali

Tipo di dato: **Audio → Registrazioni vocali o sonore** (Voice or sound recordings).

- **L'app raccoglie o condivide questi dati?** Sì, raccolti (il vocale esce dal dispositivo solo quando l'utente lo registra e lo invia: inviati dall'utente). Non condivisi con terze parti.
- **Raccolta facoltativa o obbligatoria?** Facoltativa (Optional): il vocale si registra solo su azione dell'utente e il permesso microfono si può negare; il resto dell'app funziona.
- **Scopo (Purpose)**: Funzionalità dell'app (App functionality). Nessun altro scopo.
- **Usata per pubblicità o marketing?** No.
- **Venduta a terzi?** No. La registrazione è condivisa SOLO con i destinatari scelti dall'utente (la stanza o la conversazione selezionata) come messaggio Matrix; non è salvata da Meskatech né inviata dall'app a terzi.
- **Elaborazione effimera?** No: il vocale resta nella stanza come gli altri media (sull'homeserver scelto dall'utente, cifrato end-to-end nelle stanze cifrate).
- **Crittografia in transito?** Sì (TLS verso l'homeserver; end-to-end nelle stanze cifrate).
- **Cancellazione su richiesta?** Sì: eliminando il messaggio nella stanza o l'account sull'homeserver (come gli altri messaggi).

## Note a margine (non vanno nel modulo)

- Permesso Android: `ACCESS_FINE_LOCATION`, chiesto a runtime, una sola lettura per invio. Nessun SDK Google di localizzazione (LocationManager di sistema).
- Permesso Android: `RECORD_AUDIO`, chiesto al primo tocco sul pulsante microfono (rifiuto gestito con messaggio chiaro; il resto dell'app funziona). Microfono usato durante la registrazione del vocale e durante una chiamata vocale.

## Chiamate vocali

L'audio di una chiamata parte solo se l'utente chiama o risponde e va ai partecipanti attraverso il server delle chiamate del loro homeserver; non è registrato né conservato dall'app. Stesso tipo di dato «Audio», scopo Funzionalità dell'app, facoltativo, elaborazione effimera. I pacchetti con le chiamate dichiarano anche `FOREGROUND_SERVICE_MICROPHONE`, `FOREGROUND_SERVICE_PHONE_CALL` e `USE_FULL_SCREEN_INTENT`, che in Play Console hanno ciascuno una propria dichiarazione.
- Anteprima mappa: le tile arrivano da OpenStreetMap, che vede IP e area visualizzata. Non è un tipo di dato del modulo Play (non è raccolta da parte dell'app), ma è dichiarato nella privacy policy: https://gnobbi.meskatech.net/privacy/
- Privacy policy aggiornata: branch `gnobbi-privacy-location` del repo meska/meskatech.com (commit 9187f74); la pubblicazione avviene con la consegna della funzione.
