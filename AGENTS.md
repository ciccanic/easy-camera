- Se ti serve che vengano installate delle dipendenze (es: librerie o comandi), chiedimi di installarle. Non usare la prima cosa che trovi sul mio computer.
- Non implementare algoritmi di conversione dispendiosi nel codice. Ad esempio: per convertire da YUV a RGB usa `libyuv`. Preferisci sempre librerie/crate ottimizzati.
- Non rigenerare i pacchetti e i file di localizzazione compilati dopo ogni modifica. Verrà fatto manualmente.
- L'applicazione deve rispettare lo standard XDG (gestione dei path, variabili d'ambiente) e deve utilizzare le funzioni compatibili XDG presenti nelle librerie (quando disponibili).


