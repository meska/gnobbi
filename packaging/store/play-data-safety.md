# Play Console — modulo «Sicurezza dei dati» (Data safety): risposte per la posizione

Bozza preparata il 27/11/2026 per la funzione Posizione (card t_31870216).
**Il modulo su Play Console lo aggiorna Jessica**: questa nota è solo il testo di riferimento.
Da applicare quando la funzione Posizione è su main e pubblicata.

## Domande del modulo e risposte consigliate

Tipo di dato: **Posizione → Posizione esatta** (Precise location).

- **L'app raccoglie o condivide questi dati?** Sì, raccolti (la posizione esce dal dispositivo quando l'utente la invia). Non condivisi con terze parti.
- **Raccolta facoltativa o obbligatoria?** Facoltativa (Optional): la posizione si legge solo se l'utente sceglie «Posizione» nel menu allegati; il permesso si può negare e il resto dell'app funziona.
- **Scopo (Purpose)**: Funzionalità dell'app (App functionality). Nessun altro scopo.
- **Usata per pubblicità o marketing?** No.
- **Venduta a terzi?** No. La posizione è condivisa SOLO con i destinatari scelti dall'utente (la stanza o la conversazione selezionata) come messaggio Matrix; non è salvata da Meskatech né inviata dall'app a terzi.
- **Elaborazione effimera?** No: il messaggio di posizione resta nella stanza come gli altri messaggi (sull'homeserver scelto dall'utente, cifrato end-to-end nelle stanze cifrate).
- **Crittografia in transito?** Sì (TLS verso l'homeserver; end-to-end nelle stanze cifrate).
- **Cancellazione su richiesta?** Sì: eliminando il messaggio nella stanza o l'account sull'homeserver (come gli altri messaggi).

## Note a margine (non vanno nel modulo)

- Permesso Android: `ACCESS_FINE_LOCATION`, chiesto a runtime, una sola lettura per invio. Nessun SDK Google di localizzazione (LocationManager di sistema).
- Anteprima mappa: le tile arrivano da OpenStreetMap, che vede IP e area visualizzata. Non è un tipo di dato del modulo Play (non è raccolta da parte dell'app), ma è dichiarato nella privacy policy: https://gnobbi.meskatech.net/privacy/
- Privacy policy aggiornata: branch `gnobbi-privacy-location` del repo meska/meskatech.com (commit 9187f74); la pubblicazione avviene con la consegna della funzione.
