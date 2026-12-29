import type { ModelUsage } from "./types";

const SOURCE_ICON_DATA: Record<string, string> = {
  claude: "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAABAAAAAQCAYAAAAf8/9hAAACEklEQVR4nKVSPWtUQRQ9Z2bebPZLBRvRUiRELGxNs61/4NkoiDZZBAtJiFgtaRTFaCNCKhurPLC2kzTxDwQ1YEoTEQJZ9708d3beXJlnJCoWgVwYuJf7dc65AxzT+NuRNNVIj9iVAcyy6rjLDxHszN9oD7V7kSjd8iIeEIP/Gr0hjZdQlD65e3n5dVEXTjrjBkrePNm0bBiNwk0QRED+YigiUCTaNsHYV9gtymA64wUABSP3L+cnp/JgP2tShYDHAiwaxbYXqQcYEj5IQeCJUrgfRKpKuQszW8meimKc20r2SCQB4uy3qWegjLViRKfjq33KOOZiDQi7EXuyrOKnxWtvACQEr4IS0a4TvEJFG4OaOQkJ4gTynsQshBTI28ie+cPbEvl+HZWRLFrWYH/io/u3fARaicG+83VwptusdTHbw+K6CNuCsKyV6uTOOwAWgkCgHiMABVAxp0lbhZDvDMt5stYFkMFAbZYf3ZQx2iiF0nu0rak3RIsIC+fRNAY+BPzwvppuzlguLQXKoGe20bWjonlLa/2gElkBMQeRp0L5XsMXngC5AMGKJueqqnrUbZevzmLkeHBu2biTdpIuP4iRHr1e23XV9OzzrIwD1u+lzdNWb4qpevRcm4zk4qWXWR5744kP5QrotwyGpQv9lmqod4Ne/dFaeUMhuIMc+n8I+4/UxzVZTXWt+GoaP9CRcj8BEQAOtQgHur0AAAAASUVORK5CYII=",
  ccswitch: "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAABAAAAAQCAYAAAAf8/9hAAAC9UlEQVR4nKVTW0hUQRiemXPbm7vqut5WW3ZbzTQIFAsTMrsZhdGF3dJ6EhSip160MDhFFl0IMsTyIQoigt3UhLIkqCCIikwSb3lJXU1NY9v1bHv27J5zJo7lJfMl+uB/+IeZ7/v+mW8AWAEsyyKHy0XM95gtIDEAEPwvMAZQqaVr5NKmoqGB+h4TI9OBwHpZkhLvl5e3ulgHnc1ESggy3AZh69RyUriS0pF7dy/SFFV1GxwiPX27M1PNps5Bjz9/ILa7fW28Mcla8nZEGQkCgBUCpfCu2lomzhhTL4XFxtGZ3ldZGXmzH2bJotejtSl+bdy15t7BxDIH80QISakjPJeR5egRIQQYKYNhjOFG4GUICHNMNsvjtKSMY2G/750Zcic4RBcFQ8JoaaHaRdL05ogolq1z9oQhBLIiDJfb3+luqYpG8nkxIv5AkRBTM/kobIJBDW0URF/YWwoNsMsQS+3xe8MPUkrejy08j+fSfpahqHh1f93AU13my5FY6zYm4MNROMzIgAR+rzgelaSuVBvEbKSSBVErdQIAxkiAAXA6Aboqww0UwPkBWq/bzg975fFBCUFECADhkAwADVUWg6i1zIwGuoUgvOyf1XVg3KFc5F8g+2v2nk1QwUpOgoiQZUQiBEQkhXgedtAEYzYnaVZ5prl6y8mm43M5mAuH24E8Q0GLmtHe1EqhHY20PZAW8eqCMpQogPlc6ptOk+oTJnzcwbFxuyBTEqecRb8zBqDTLSFC9TAaC7Zb0H6mMT6PNsq8NGVMJtxRtjsChz/rsXFL+hq6TZ87lGw91TKCXQ5izgFUJmFZxEU6S6/j9Mgna16bLTjZbeJ9scnkpK7YEIzmvwilxLT+DQH1KqT12jDLIgB65h0A7MjKgpnVzV3jCRmbVLLAHx57fkWgNGar1FdboBk+2rf1WftMIFAx+FG1T1/cfmNO2OmW/vwsLItesAWKK/T1XOHq4QsHqidcdpO3Ked0V12mbnHfgvC/QSH/ZX0RPwEM70io2f5PqAAAAABJRU5ErkJggg==",
  codex: "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAABAAAAAQCAYAAAAf8/9hAAAB60lEQVR4nF3TT6jOaRQH8O/vvWQIkdQww9XYGBsuNQt/yjRzk5UaFuwmNWWpsJNsZKPYmGyEmGFhJcpEMs2MGw3mD1NjMhR3CtlYWE199LzOe7t5Fu/7nPOc8z3n+z3nl9RBr/6/wn2M4xlOYhE+wcL34/sHU9FhC/7FZkzD4rJf4S7+wmUsqbxe+xl6B9N3/I2Vdf8cP+MClpdvJg7iOT5sRVMPyyt4rOwjVXlr2WtxHEvLPtHsQfKqCv4eV4rKw+I8HacacCWNVwdfVsFeA/gNOyphrABu4Lvi/D8OV7E5OFea/NB8vSQLkpxO0oR503WdJHOTzEuyKclHSYabPkk2dF23PcmWJMsw2lBf1BTW4T/Mrg76wlXlpdX+rTaF8m1rVINfsauc3xb/1/h0EsDKxrnu/5QGjerz5liBp/hm0kSu4jpGsL50ulfv1/BF7cnLXtd1vyf5I8k+/JRkRtd1o0laxbtJjia5mOR1zf2DJONJ9iS5398m3MQafI3H+LE2b29V/QyPqu1L+AV/YnjA8VB7GKwndmJ+2fuL4u6yb+Ms2pQmEtqKPsD50qTNu30XrZMz+LhiNw60mPwt9PcZs3CsBeAOnlTbq9Fmvqd8bdxDmDIAmgAZ3EvhthsHaqwNqK35yETlOm8BUbaFQZx1+ZgAAAAASUVORK5CYII=",
  opencode: "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAABAAAAAQCAYAAAAf8/9hAAAA3klEQVR4nK1TSw6EIAx9jHVp1Og13Hj/M7jxGho1ulPDpM1AgInM9yWE0kc/tEUB0HCglEIMWnvXwbd9zYegMHqe57I/RXrolmXxOHJJNu66DkVRIEkS+xzmzvPEPM9o21Z2Y0NhlLqukWUZ1nX19GVZgoieakTugT3yYuOmaSRdBmfW973lLx0wTIRxHLFtm8jHcXhc1IFBmqbWgOUr3PAj6IrY992+l+W3HWitJfWqqqTqpoiGizpQSsniNnLVXZjWvmzjMAxS9XCQpmmSAYr+hW9G+b+fyUSKIczsDjhjgYpo95v+AAAAAElFTkSuQmCC",
  omp: "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAABAAAAAQCAYAAAAf8/9hAAAB9ElEQVR4nIWTu24TQRSGvzOzHl/YtV2EDokiFQ9BySNQUVJAE/EKQEOBhNIgLi2CFgnR0IFElQoJxKVAitIiG9mJF3u8M4NmNmvsWAq/NLtzO/+Z/1wELncGvdk+cAPoAYrz4YESeDUpL9yRQW/nqYi6FULcB0HOtQ6nXxFFCP5ZJKiSHYgPQXxyUG+smzRQqGgcN+PwGaDra4GuNnRUO500o1GUaEVYujnWz0XiAlQkQIvmt51we/c6e7s3ObIznMpZSJcZmj8Y5rTR7T6vf+7z9sc9crODDxWJoMEyesv65NJn4oVFAJNdpKLNdFmiDDgTkDVVWfy44BiaPk8OXyB6wN6Vuzz+dp83Ry95dPWAEwIPDq5RujHeOzpmkLyvCJroz6uSY2+xyjBzS6bLcXr6Qgmzaky5GJGpNpLk11CrWYqFIohJSQ7SIhPDXLeweUDrFlpaiKSYr5D9m0bWgA3CSajSP2bG5h5bOGJ643o7rRuIngpanQyVFcSqsEU9VoVxps5UM4ke2rrL5/FHnn95yPfRe4zuMs+XLIpqy3BLQggeo7p8HX/g0693ZGQM80vYIVR9TagVnhFQE7imlEMMoe7RyQoqt8DhmKoRVuKVDdNVKW810wZEMN0i0dvyOD5z7ei0mf7Xzt7VBaP0Su1GO/8FC7fV968bUFEAAAAASUVORK5CYII=",
  pi: "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAABAAAAAQCAYAAAAf8/9hAAABEElEQVR4nKWTQUrEUBBEq0wcEccBBU/gIbyBx3DjKTyEe3fi0p17VxJB0CuIa5mFQVw5jvOkpYMhk1EhBeGT37+7qqv/lwbC7R9grbvXwsI2QwmX4IbZ9gI4kXQg6TO2W2oKSae2K6CwHfEfAEWu16zGUZ4p27llR9Frsj9Jupe0IelQ0qakGeCuR+VyV99yK9vHqWwqaT3Iw0Rg/leBwATYk7QrqU7WEbAT00ilvR5cZb9vwBR4BPYjETgHXoCLdk6pfozzCxW17RoYSQoFk/bBspP4kSZWks5S7nuaN8/47LcCW2nis+3LRmqaN04zt/sKkOtNMjzkvONqN5fmNovfdXKGYdVjiplH//+KDcIXRDWtIZNOBgIAAAAASUVORK5CYII=",
  antigravity: "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAABAAAAAQCAYAAAAf8/9hAAADCUlEQVR4nIVTXWxURRT+zszeXXa3dMuypbRQSjF2qy3UmjQYX6AJQRMtUhLjDz74IjHxzY1EkgVZNPEHGsIDjwZ9MjExtewD0URDSIUCgkjRoNJIU5K2LG3Zu3t7d/fOnWNmaZtaHzzJZObL+b6Zb86ZIawIZhAR+Pr1TZb7R6g3fld4ao0a3vr2mMcAEcDL+WI5yGQe4S9GetbdmU6c88rhL6UTPr3hUt1X5ZefbjS5Eys0Yjmwj6TMEZwvRwfmVGzHTLF+Lu/V+doL7xJu+KQ5PXXo0L8c0+Kib7BPZvuz/seX+7tdNzCsZyMP1k4H1OZ7nn5s0kHzjNNQW6o8L7/78WK2v1/2DQ76RhdY3KBzbSdlkUWulNhf9GKR+coa8YCj0glVUKkp+H4pJxJi9lUAF19U6r8OTJy+8br101Ty2kO34XE335gPFlarRAGqNW/rpD0daSlOTsbsuWe7hk65iwUVRpjiVHX+/l5357SzuS1nt5fm3DaZU0kxIZKBP8Nbg6O13ep2XXfrnaZtXYZ79qUhsXSF4cwrAhjQ9+eTO7xKfchxm2wuxaPSr4mw8RhURU11BT8Qj8bV7E4AIz9vW0cYWujCZdGjzewUm3rdwkbPn2+s9f2aWV/hTFnj86IIzNy34onxSLO6G9nSa7gfHnumWkQCM4GIW8782hB0EyMo1zeTZ40KiT23UzRhSE8e5/URjW+jhJ6YRs7yePs3h8V4Os1CbM9clYbE8xt2qkp8vVaW4wNvGHFLZiJoxu/v0ZTysN9h2HkLCTtEu6s1kxBi0T4q0ReIV62Cxqmxg/Rbx4G/rPEPmitmdLzF1o00jfkan7kSssDYy8x0RUJX27jpRPkpkPW10DRT4+jnbglRxGGYX7Hw7pnSadBQHCEq4zwB7Uzou/k+XRBPHHUiJMU+Ypoi4J1bR6Vd1SyJq6C6Hn2XXEk4oIEJ1niz/VOOUctJtxeQXcKzfvj7II3iGAscoUfXWhkLuY5PuAsarxHhF7Qdf9hkXCwR/i8WOFsGONrxEbf+A3/3VYRwYfX/AAAAAElFTkSuQmCC",
  t3: "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAABAAAAAQCAYAAAAf8/9hAAABUGlDQ1BJQ0MgUHJvZmlsZQAAeJyVkL9LQlEcxT9Pi8BsiBoaGt4UDRbyDGppUIMoGsQK1Kbn8yeoXd57EUJb/4DQf1BBc1vSYGNDQxA1RW1NTQUtJTfue4Y2NHSW++FwOPfLgcCUKURtCKg3XDu9mtAz2Zw+8oKGhifTckQ8ldpQ/PP+1seDn72bU138T6FC0bGALyBqCdsFLQKk9l2h+ACYtDPZHGgtxWWfTxXnfb7wMlvpJGg3gG5VzAJor0AkP+CXB7he21P/Kqnrw8XG9qbqAaZZoYqDoIZJE50UsT/yC14+yS6CJjZVylRw0YkjvIYiOms0sJgngo5BFAND7dzb7763X6TvHT7DckdKedn31jtwvgihdt+bXYLxUbhuC9M2PSsIBEoleDuDsSxM3EJoxynFDP/6cAKGn6R8n4GRI+i2pPw8lrJ7AsFHuGp8AwOnYhNzEySbAAACWklEQVR4nJVTzUojQRD+eronyajjMEQDguSQCOLmFPwhEBZ0H8Bn0EMCkhfYN9h1hVwS9r4348GLDyD+EPEkueWSBFSQRBcJmL9Jpnup1mQ97MH94KO76Oqvqqu6GAD8zOdjv0ql781m83O/3w9LKU0pJYi+709W3/eHUsrfjLELy7K+ttvtOvL5b7F4PF43DEMB+DA553XHcWJYW109ZowpIYRnmqY0TVONKYQgx8n+jZJz7pGIaZrHiEajTwDkGz+agfbnnD+xmZmZYTKZFDs7OxgOh+j1ehBCwLIstFotXF9fY3t7G0qpyXmj0UChUCC/kfA8T0QiEaTTaYxGIyQSCQwGA9RqNdzd3eH29hYbGxvodDqYm5tDPB5HqVTSApxzgfn5+UlqISuker2eKhaL/0z99PRUnZycqFAopKhuwWBQGdQexpjmrD2Lfr9PnYVhGPopRNofHh5ic3MT5XIZhsH0kzjnECRABoHW5+dnnS71nkTpnHBzc4OXlxfkcjksLS0hk8m8BpGSCvoXj4+PWmAMEiHh/f19bR8c/MDW1hc4joNut/uawRik2G63daUJdJbNZpFKpXB5cQFragorK59wdXWls6FOCd/3RwAEXfA8D5VKBff395Po1WoVi4uLWFtf1/bZ2ZmuB7XUtu0RTCE+9JHGv/P9RwqHw08GGDunYAAok9dqvgM9iyJTRCLNDGOMfJnruudUjBgNxv8MEmOGWlhYqO/u7sZ0FBIJBAJHnPMHGhQamkAgoCzLUtPT08q2beU4jnJd14tEIg/Ly8tHe3t7+vIfKW5PtE6uNxcAAAAASUVORK5CYII=",
};

const VENDOR_ICON_DATA: Record<string, string> = {
  claude: "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAABAAAAAQCAYAAAAf8/9hAAADMUlEQVR4nG2Tf2iVVRjHn+d5z3vfe+c21zYn01jTO9lwOgrCMCIhCaQyB/F61SmrhMJo+yObl4V0WwU1VxQohAr7QxJxFyLwH4XA1Z/inEFc5203MdC2Rt396v543/ecb7xbRg3PH4fDc855vs/z5fMQEdGI61og4my/u3nqg0Nzt/oSfWE8jN3qc1tvJxPDV7u7o0ilhFYsCTc3nTZMhCDgKEDVwnjrt6MHV4UxZnkxYslra5oLigcGzPXel5qyx7oefSAg4WE0tcMiImvz0MiN/F/l4abaquZZLrvhA2Js8LS5s2Ugvfhjn9vauHr1DVDw7ZJ8KrWcYF1p7df33+8au97TGa9sxNszC8WCrazjYQXhNRHGsj27nErLulQTc+pAuLSUoD3DHKpMJBP7a5zIOQMT5AveC0R4bFNDzfDd/MJuAzrCRKMA2jbWVb8++cf85enY9O411CAz9LthnH7D5jfP+GO9r3TUVztn6yui2+7PF75iok5tzBwx54kpWmGrJ7xA35ku6fanv0gXH5jIK13N9R84LIwvA4OYASwAxlGWWCLBYsk/rISySvgZZnnSM1rzRHLvScXMBphl5j/B/KsxaIlY8o4xqNNAKAKAIEL3mCgqzNNEnPED/YMSwriQxA1RlQGtY6CNgFlPG9giAkALswjTPAiTQvydr3EzZiMbHxrJPaSFfWuV8CkD6vC1aWFmsYQRGDOpNZ2NKNllgG21FU7lzGLxF0Fqhwo/Xu3eU3P3eNeZmK2mtMGUp00GRBkA9wIDdiyrnpg64p9c2OmUdcNssfQsg19lgDibTLRVRNSoMAUl3+8sabQp5veYMQSS5wCSiOKnPI1rTLTFj5rtIVhLKDMTPEOeEvp4/Ufn15eMFB6JOecsWC8bkhBZz2ZzJGarjQSME+i0KvG1iaPuhrD6JRK3fnYx1/jh+ZO55KEmmzG+UPbebRm68DOBdhIhHx9Mz+WL5Z7m2qrBAP4VZupVEV7FA98Hy/3/44Nf9raLocHWEyOf/5RyI1TE4wROh7TyifSpXH+iXbG9tfXTi9+sNP9/KxzbkP2J5N5M9ti+5/8r8u/4YxnCvwHT04WYHb+RIgAAAABJRU5ErkJggg==",
  cognition: "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAABAAAAAQCAYAAAAf8/9hAAACuElEQVR4nHVTS0sbURSezNzMIxlDmhZazIgBFU3RCq7iIi7EjdI2UFoXxSJi8Q/YjXSZRSTqyi6E7loDKgqCRVp3ASFBtDAbi6DQgI/ROJlHjaPJjLecwRkftB/cmTP3nHPnu+d8hyCu4fF4CJIk3XdXV9eDra2t5Xw+P9fZ2RmA/dsxd0BRlGsjhIjGxkavoihGpVLB1WoVS5Ik19XVIfDdzyHhYVkWwfO8p76+HpmmSfh8PuT3+1lVVXVVVc+DwWCI4zgSfJFIBHEcZ+e46O/vj4ii+OP4+FiamJh4vb6+Pgd/drC9vZ0TBAGNjY3FS6VScXNzczmRSITdAy4vLzHQ1XXdTpiZmXnf3t7uS6fTr8bHx1+EQiFPT0/PI/BpmmZZloVVVa3aVyau76NpWsU0zfOamppgJpNZFEXxnCTJ78CkVCrhpqYmAWINw1AxxjxCiHYZLC0tJR26GxsbCy0tLcz09PQ7+C6Xy3htbe1ToVDYLRQKv5y42dnZD3c60d3d/XBoaKgZWhSNRhkIUhSlCgvs3t7ex1C84eHhp/F4POjkkY7BMAxiGIaGVmGMHW24foqiSISQh6Zp5PV6b/oOWFlZmXSoiaL4DRhMTU29gWJBYVdXVyfhCvv7+7tO3Pz8/EfCgWmaWJZlQ5IkBZygQthva2vjotEoC/bIyMgz8IGoQGRnZ2fY7YJpmkQgEGAvLi7s4MHBwbeGYXwZGBh4eXV1VU2lUot7e3uH4OM4LsjzPKnresVlkEgkwiCOg4OD38lk8nk2m/0K9B3s7Oz8DIfD1OjoaKxYLB7m8/mFvr6+J+4BAJZlidraWrs4ra2tLIjr5OREOz09LRuGATqw+y4IAkXTNxKwcX+YGhoavLIs/wERAZOjoyMJGPxrmFzcHlVYsVgskMvlMtls9nNHR4f/f+P8F8D4kq8RoTlWAAAAAElFTkSuQmCC",
  openai: "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAABAAAAAQCAYAAAAf8/9hAAABv0lEQVR4nG2TT4jOURSGn/Mzo0YNisn/pCilZKHGQkiKhdkoWdiQEiUrSzspKU3Z2EhZSVmQIjWUjMlaKaxsZGNITTFhHp2v8/t80/edunXuuefc+573vicYYOqSiPhbfgNEHS1EhINq+kxdpW4cEM8LuxY9B+kPpQtcAbYCX/NVYLpyn0XEbOa2SJqeyxL2b+ASMB8Rx4EZ4BCwCdgAPFT3Z/EiJNZGPavOJAfqXfW6ukI9oe5QV6tP1NFEkWuoJUy9CBwB3gLjdfd94CnwApgAPgM/gfUR8SEfbrLHfAU4CJwEflXve4DTwEdgKXAZeAPsAsZaDpsiYzkwFxHfge1F4FREXIiIU8Dm7L84O5w8qR3Cm+o/oQ2ru4Fr9QtZ1No8cA44A3wCflQbCx2RpFOFjwrBUeC1OqXeKdhZ9B5YB6wEviWJTf07Rc5LYAS4VYmzwFXgHTAKJFf3gAcRMdeVgXZaGVEfq9vUNeoBda16W71ROa/UiT5F+l8HO9Xn9f+5vqjH1OTnpnq+8oYHSrkUluzuKwnvBbZUz9MRMZnnEfGnf3oGDErFlqXYeuZlkfUFKqmNJ6p2rLsj3mv/AFHMFTI7wYIBAAAAAElFTkSuQmCC",
  gemini: "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAABAAAAAQCAYAAAAf8/9hAAACbklEQVR4nH1TzUtUURT/nTvvvebDEo0ZpyzUjBaTi8I2FjEI0WaSAlHcRQVjEgi1CHIjQxi0qnZN/QPhFEUlfS4SqkW9MQgTg6BycMbJTHN0nm8+3on7xK9m6geXA+feez5+v3MIZcAASZsNhbZL6xkaSjJspzQbIMoFQDDokI+FaVyUx44ZDDrKPRXlssd8PuYgFEPxtCc8O9s52K90+s7xSmX/hR4Oq9J+Pnayd7zrAj89fZ1vn4r2Sl80rNt360Eb+o6GFeq+lX/XdXb/kuJ7nVBrnCmXH2lPrZEQ1YfvXN3zoTnKarwbBYBsPogZhFdwUKt0AvH+9gPzmd0PvxhN274qXiu9yYepLQ1iRnWnctDaRi5R3Kapn5XhCIqrFYwOBrTNptaTnm0YGJ9t8ehzLVbKVSumnD5kHC6LVCGIsUiMPsPAzbEI5ewKZp/U1Fc4c+dzOe34TNZfF5/ZhfcLB62RxRNimhtRFLTSpwWCEBrAeXxn4AHyuKasiMEOxnxFHulCARNaHkktA86YUIvOUvHLkTg6GNB+Vhd7dOwY0I19no/Th6zCQpNwZ+tARc0iVWYpbUFZI3FMOm70Pd/6hrSpR6ic9BvFSkuwgCvXKMhCii20xf8iURCBpQJSxqjerF45+lb/Zf4OWa6JrFmRgOlJwnSlF/MmQlIBKSPANByhVSmxHs368iDVPD7TW/XsMtfG7nN99IU9SMuf/8HBKhjUEesQMe8PchuBb9qSH3NVVj2m9zI6O63lmVtD6TIROOYNEFqHC5Yw7y25E3fRGinA+0kmKym5/HJIYglwvey219k4Ek3aX6k0wB+s/Q+Qew/VWgAAAABJRU5ErkJggg==",
  deepseek: "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAABAAAAAQCAYAAAAf8/9hAAACrUlEQVR4nI1TS0iUURT+zrn3nxm1DAUNK6uFm5QeSJCtLBdCxWAG0yYkKJB8RERLo1F60SKCfBQG1aJN2EoTXCjkogyzMqFZtApaaWWJjxn//7/3xB2xLIg6cO7l4x6+ex7fIfw0oWQSlEqBHJopBxVXQPqOk1kbA5D8jgEkk8L4T3OxzquToh0mBzo6yDpQd152UogSI1iEmDLlqVqTCTorN3rjb2dQA0JVfw9dWUtI7og3yS727F0RrlIKZC2gNODuzLK/e+hOdCreEp6M5amH6Xl7kzXfZ0KlCe1pOtws2xTbMS/CJX7GBq5IgBkwlphAjGkTcH2OxseAMeM+DAPrry/kyMKsfcMK9kY0l0vCAIjksMeatcAKiLU1YO3xZhXB8yUfm0yIuMAaVjALcxhk4aMahNpgESesYDrMoFoIDZEYbw8yNlQe6+W0fcEKpSrKr22ILiJ2Dbs80EnXXTYM4nwrGH/aQyP93XQp7X/bEwT2no6yhsASMG1CPgAgFcvDOVefCCYhQo2N4mmCKAuKJxJy+9MWRIZv0RyAxnirGO3hDCuuD330m9D0iad2BL5dDBVPgEh6RUIWK6PMaOnrI1O6H/7qfAe6qMn4mMqmqfCAQO3E0AA/Huqkz4mEKEdC8bNSFY1ibDmDqwNddHFlrMGx9Jf5kZyigiLW9oNYgIiNCN75hJqhQiygHeIIeKCTXqaX0Ja3AW11rabrSJMUgLghf2vBhBF4ywEfJEY6kgs3nVcRu7Qu4eS+ImKwS2Wwh64tfccF5XGLUjIL4JBSKIvGkIp5aDIhHvlpPNEe7xPJrXPlJhLIyj/Lsyrn2uZ0WY6OnRLBXlgoYnyFmMlFX3UP92ab+3fLNuVf7yKU9T93Ye2mPQO4OAUpL4ekKkAz70GjHTC/r/Ev+wEYxD1BZtqBugAAAABJRU5ErkJggg==",
  zhipu: "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAABAAAAAQCAYAAAAf8/9hAAACOElEQVR4nIWTz0tUURTHP/e9mXyONtQmkLI2QQa5GvPNc5MI4SaKgmneUySC8I8oY6hduGvZpk02mlAQRsuaIBmlaeEiTDetGooWMen8yPfeiTv6RgfLzl3cc8/5nnvvOd9z4EARdbAf2gE5MdKruB0hL/lOvXGcsxKirDKfOIbVMLhc7GOWeyqMQoy9wakypsDXwrzaKBSUL8IUMKV1bdM+jdHY3R/kmoFW6ZGqRkbHlRGB3q0N5uOdiMTJEvBtaU69jjCpSUmUeqir1KTEzU06jZA+gQHl81hiVKxuYlsVTgcGRiLJWq0CVZPuzoAbCj6EBqtBFzWjuwdZnlGVUDinIFOcVzUlPPhdoxyG1Jfyar2+wVMRpleeqE2N0Vgd89eqOtfklN5tVy4OTch7x5O7kW/givTuYyE9Jv34JIvPWLRd3sQtnEaNflMxeijBQ6WgscltP+C51cWK32CxmGfEyeKIya+Y8hFl0qRF0dwjisy2lwyktaKzv623SSojJ5spZGXYmZB3tid3It/gVTmxr7ku5CTWDPDkpu3KW62nXbmfHpcv+rJMRsyhccnbrkzv1KaQ9uTWDpXxFo3mFmdCk/MRjYkksWoFTwO7jpCv/oQOn8P1OGNhyMcwYJ2jVLcbqYRVWtjTSJ6M6kbCZ6YCQdLEC+HH8qx61Ur1kiRKKeq7ueiLJiU+6MpIZLJdeWF7Mtc6Z2VYY9pbea/kxLDXuG75LETDFISEiTKf/zVM/xFd8YNH+g/iCQqOjwfOIgAAAABJRU5ErkJggg==",
  qwen: "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAABAAAAAQCAYAAAAf8/9hAAADDklEQVR4nI2TW2icRRiG3++b+TebTRMTc2i2FjyhDbGIlCqrVlNrLsQUNMIGdcVAqT+2hkIVqV5t9qKXUg8txk1QC4W2LlUvbMQeaFIkRkVRIkEvBIkYmmTTtGm23ST//q/M6oqKF74Xw8A3z8x3mFfwD1EAYW/HQn1VTWmbWg1WufLl+k1r5zACnWwB3an2djCTkdDt7d/xdBqSyRCRqvmHQfSQ8qinkaOZjPgAysC/JeV3QRFI+Xa/c26zEGuK65vGqy5eHDdWo6I4K54UYAxhJQZh9tD7tRPpNNXiT3hvgtWLsZk6AHe3Bk2DM7MLj9DKDSCKBJ4RQAUogaylSFsy+UMXgKCcwXOJC51U3EmPCwb2i+xo849+17wvqjeL5VU1SrEoiVGB1VVYaTNGDr+RjZ2X1D35uqgGn4pibGis9WX8D/XtKDweRMKxgYE1c9YLixuhug6q3Tu3TB8b+jz+7Y7OfNxa6RFrV9QD1DIaIHK8dTY2k78134ISmwcGamddD6Sj45y9bXlDVqx5DFaG13U09y6NXai+4kU+FCOb1brq8VVU6584kJNrLoM9OwvdNOant96JTuro6EOBQg+QnAe4dfr8zPbXTscLIXQfgDyBvDF8xcF9qaWuvqcX739zqOYjYXhXMkmjbsmOt04QzIESUdFdycRU9dBww3cQHRHKyMEPrv++t5dRkvvEmld3P3vlDoKN8YZr92p7rp97E1PVCr0RYIEiWxpqYy+lkVaG4f5SENnv0o4VL6UA3kLwdrV6DmBKEf5cHqP/wOymMORnYjEJK4dheHnw1NoTla6/+NRi0zI5LEYbafiLGLVq5HVXiqZBxdWpCQi+JvDJ4NmWdy9d1/Kxv/23WOWC4mrwAsCbQE6B7Dn4Xs1WB5c/oRuFM8bz981tCE2YECsrYg1DK43qmTOsWl0yNGfUaB092XPoSN2JPxhnLHHu+2/5Pj2dXnhSLLrFSicMTja31adcrAL/ZaayE10paRftx2SyX3I5KfndS3ETLj8Io8vwwm/ePt74a8XyFe530XxGvd1/WO0AAAAASUVORK5CYII=",
  meta: "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAABAAAAAQCAYAAAAf8/9hAAACtklEQVR4nG2TT2wVVRTGf2fmzgyv5f2xpthAUaRBEwgrVigbXUoMG4QFJkYwXVEJaUIDCO/Nk0hkQYLGGGqMbqEmRhPCSoHARtwQE7EUMAUhbSihPKR9b+bNzDFzH4EaepKb3HvP991z833nCAujqg7gcBVlTNJFc5ARSva/3ALAglDprEVyC86mg1VBJGPw1gBecR1xa4pv5HebO60u2ySl2nqNUrCeR9GfhDLeeVzU4T11EVF2Xq/jFm7gl3+iULnM4N0zfDjRa8lH2iFdwTUifqAY/MWn7eM5OeeKrbLrxsdUBk7QuPUHmn2LyBtSWbVdZicvZC+v/JVuN6TJ+zQ5TyHdwQvu58y0q4R+Xfhooh+nexyRabS5gdGBRv6mOzj5met1789KZZIlzjaqZuypBmH0BYE3hMqAQ9C1k1JfN8njmiXvvV3Iv5aefOWQOu1p828j9W9PzlmdhiYCK2AWH0E1JU52O3j+VpLZFv6yM1aYuXuJtTBMaklv70ukUSp+MMqu8aX0rGlzFSEs3qPVvoJmWx38YC1GrvF1ZZbTOIxuSKjr65TMJ+qaukTz+5xy/4rAmAPW/7WTni3kOFfwvJUOS0suQWHa2jWV2yqKpN8Rpw+JOda8efcrbdz5m64Xh73Bm+sJX21RxUV1Bj+3UZMMY/qsXXskohaP0ONupJkOE8o8F95KMk336JKSR1fxpNUglAS0j1hFqEW/UPTf5nFyFLKMin+QRvssh/13bI/kMSapGfrne+nt/yBt3P8RYy5mxdIxkuSyUI/W4bg/U3ZXW3AjvUTb3QI8pIaSd0oV4RGBcR+c0nLPu+qDzsXTKmzuNNKIlunhTZIkIjbnrFid9tZnc9HZm4Pzm9QUKumDqd/4cvnMIkP0ZDaev3z+7ik3J1TVWCcWAz4Lsbrk2CdF/gNVPC71rot2NwAAAABJRU5ErkJggg==",
  mistral: "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAABAAAAAQCAYAAAAf8/9hAAACAElEQVR4nK2SvWtUQRTFf/fNvPfYQEIIBBQMVoaAmtSKTQgW/gU2FrZaWomNmkqs7UUQRAvBQgSbdKZIoZANiCFgssKKGw3mY7Pva67MvOwSY2zEAxeGe885986dEQ6gSgQI4ERQjoFqqHueiuD4L9C7wRFdYV5/8lZXuKELWG2SDDhNkpBb5uYBZ76vtZwNY4HlIiPMkdKUWcrDTeQceRCscoYRLmPrpl5rB6xv7KGUtJnW19yiYIv3PAm1Ga6TMkqLaSpKOuz1ZXZgsEnMLpaMOcaZY5MNuc/j0PkV9xhlgg6QAT3iPw164t9B6ZLTJiKnq/N2JtR2yy4FBTkOIaHnX0mPGKxaIUXYxyIYhCkiPoTamq35SkUDIfN7K44YeMgganvfr0b9A/qcQ7Crd7AKkjdTlwwZiqx6Fk9kD8ofdpId+zywhsurdqz8VLTS23FqruXdyimF15poco1MoBS1Gc4iZdqSh8WKbYwt2crEIRpjSz7na4GjNmiCdj3mkR8xPWmvxEPmdL5TLZtOuZg3pDgxO/zRD/B1YWcq2de4GrcXkmFzvuhW61m7fBMu5BLUx3aEboJuG1QT9LPhe/+e/uxzvhY4Ua3xYVuOl2FLBhPFyJ6j6jlUIr7opXrJG+942nGc2o8QsZhdh245qt/X+a9QMMfFCzB9jj//jfcLrlLv+KNfpH4AAAAASUVORK5CYII=",
  kimi: "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAABAAAAAQCAYAAAAf8/9hAAABcklEQVR4nJ3Sv2pVQRAG8N/Ze01Ag/+iCAqpLXwCK1vB3sZCLdJEH0AQUolPIIiFpEksBDsFLRQUxCYgiPZKtAgKKTSK956s7Mmcy+FwVXRgdnbnzHz7nW+n8i9WVeTMcj4ymHGm/ullwn7cwxMsRemglMf+KB7hKel2AUmjnbXM/TTyeIgZnMMcPrR3BcgYl3G2SeX6oWpAXZ8kldSpwiBjCzW+dQDKeRaLGJE3zJ++I9dVToMVPJddKsXz+BRAtzAMNoXB+cgXvxng5fvEhj2ZtoP21zhfjeZ1XI/cTrMu5+RdI2vD4C2O4TWeReEBXNyl7wHeYA3vNQIEkF2AzQ7VP/lHLIRGBUSzdOw7vnR8K5puYAPHcSHAUleDccRVXIv8OG7ajnglGg/+TcTPU2bwRO95J5Z6he0E7un8Z7+pmsagDsoldkUr1sa2ZqJ+C9A+ZTtA06wwORz7fX2AHyijeQgverd2tbmLvXj1m5r/s1/7AWv1u1PN8QAAAABJRU5ErkJggg==",
  minimax: "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAABAAAAAQCAYAAAAf8/9hAAACb0lEQVR4nKVTW4iNURhda+99bnNmxrhFKbdIpCg84GHkklKKcihFUW4h8ibqOGnywovwJhEPjBLlQVLy4k3KJSXlvHCoGZeZMXPO+f9v6f+HIcSD7+nr29/+1tprfRv4z+CvBSW1BTtDr4squaDRRfUf+hQy+Zb25qkG6q+Ki26dQAVi2gq47xfLKDvNKWWTg97YNiB2C+HjsZ/YssXl63ssdp5Oa4YerV2R9KhUykpg+I5KVKzyHI0k7/EabzHvR2xW4TKTCXQMNHQ1n9FyCeNT6t3djYR/EESCqs08OL3Fh3l8cfJGD9gg0Qq5URIjAJH37CBZlFRPkLFt9Xo0vzwMQLd7M+PwGIsalzPBZ97N3j8RGPxIuGSufdOJsOFcxoHGppWVUOBKOdARG2MOxdMgV+txnw9QXAxSf5ZcRjJLw/yov76DhHfVCUeORYF1QXFBoV3EIJSI/FfzBhkyo0BECc/tGWAqgIK8Ikn+Z0jAfmdDOcgMkpyom+0qHIdwXjEMqcWJM5aomydc4ceQ9GkjACJb3ZRa1/5q/8DSSdWTN2KxjYQxdcZlZXpm0GPB571LRFQujq0XZIJODz4ctrGHfULZvXcfgkz1pkW9ga6jafY8eMsRXCPz5qAnLa2ZrsjqhVwuvObFe7tTr66h5JNFUhMvSSxpZfGozD3I+rAZTbdOiF8T8cTcrdunQbvsFHbxyp23KpfdiNrD2wjV5u5d1RY4s/j4zLmPS7fu89Ry5IaKgC613bt+5df+dJW//Sqlxadn7wK4m+S1PrtQ7NAsmvtSHWfd6Ufr7PRYtsxYqSSL9XsIJa/O8sjgf8VXgzon+oG/fXoAAAAASUVORK5CYII=",
  doubao: "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAABAAAAAQCAYAAAAf8/9hAAADDElEQVR4nF2TS2hUSRSG/1NVubc7k9hBjZuYjs5gRPGxiKZb0YziRhDEATu4URARFNGF6EpidzaKYHaC4MZHUCEtjIKDijY+EHzLmKAGJcGorWJiYh4d7Xtv1ZG6oY14NrWo+v766z+nCAA6Uiybs6RP7eSGcomMMWhiQlQS+rTByU2rcEQ0kz6YZtHaSga/FJXg9h28PlKGs4JQUQwAZkAIYIoL/D9gLh84IzYywyMCAZMixGA6txOzpcBzQYh4AQIiKLtpGKZcIej9BqetU//3qVxuwG1oy5VEBFkNYG+5g4in4VuY2bLQQkAwwakKnch1tUWdTXOGkM4AYAod3Eyzyn9Gl6sw1/ND53DLIJQECkV4BAwEDHP0lTd9aNiJYAQX3r9GM6wQZVj0j2AKAVO1AVn6DwfC1+jyPGyT6vt8PYr66BzUR9oe91Yf6TSxLUMbZ68bPw86FD6BTu/iaVLjpRKoLpPgRwOma3BULDtxmcZ/TTuRv/FIxdwlJigUMVTrfntRbB+b82l7GBYzOKqAf9+BTr00+9Etx3evZXdqAj6QQWtrhtm/KU1BQRdcRe5HE01ENkeGnWMqPwLMi4HvfwEu9QWvOhaqXKqbia5SEVdgm8bgjEAfV8A2QNp4lTCj3nig6YtYUwP0F6EvvgciEg/tTNDft+SEcRspkHx3rwpANQfaBmVkRRRM/PBJ/Zoe0VgDXMsb/upZAZGfaM+qEExls8KugV/4SzhOlfG1hpQEY0AkWsI5+CcHPB005EogMCYakmN2UIDnmC+RZiHLZJOIuoYIRsUqlR4u7HtQt/puijskYouHqmoT/sdZy9nEG4POydw5HFpbjT037q8Ye8rJD3f00je53aE7C5cOxhP+nVnLmeuS2sSTuu3PBo6BQRXg6kXt3S0r9TNOfrj7bOnbXNNv8MQdNQkvoUheB4lKIsDooJ99MSZnBDOnp198dRYMHs5feHu8b+vW7ylmmSWy/+Gn1TComkYvWZfkXDwRjMaTgYk3cNe8ls971vP+ytLJVMfkzaX6ART9aH4GaGPrAAAAAElFTkSuQmCC",
  grok: "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAABAAAAAQCAYAAAAf8/9hAAABVklEQVR4nJ2TMUtcQRSFv7vRKAS2UmNjYS1YJUVEDEQJ2EhICFj6D1LEMinS+isCFlZ2WoqVCDYp/AE2iphEi0ACG7P7yei87KyuL5ADj/fezJl7zj0zA/8BNarvqCE1gPQkdCKiUy2OCP+l8KBuXB3LAgz0sxcRbXUCWAAeAV+Aw4j4ob4ETiLia9nKNaqq6if1Uj1Vj9QzdUZ9rX7u69KuvY/e4FWpoC7l8ZX833VvJqojmfS2JKnL6p56ob4r5xq5RvWeBc6BzUSIiD/qG+Ap8BzYAeZK542ePmAY+J23LAX5BPgZEe9TMaCVOdwX3qTaUufVQXX8Fi8lv3ong1s5fFfXKKA+VDfUb2ozcXu20K6DZ+qHHOa2eqBu5aLH6nTJT4ii0igwFRG76hCwCLwAmsA+sB4Rv9Li6lj3OFAfl630Q6n810ENOR2scr5de4nqlOtwBb+WJZKTID31AAAAAElFTkSuQmCC",
  hunyuan: "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAABAAAAAQCAYAAAAf8/9hAAAC/klEQVR4nG2TTWhcVRTHf+fe9958xUTSppkkxVrcSXEhUluoHYquFBcqQURcGkOhC+1WFy4EV91k0ZqFLkSKEQoKKrhJp6a2CyutXSSG6FiV6TSxVjNJ5s2bd++R+0LBhQcuXLj8P87/niMAqioiouG+cGvnmLHmDfUcd85PioAxpn1hzTTPf5TOm4+Hl7wUIAFRuQ9ebLXKd2TiTBSb16M4jgb9DJfngRMbxeytxbxzbZAvfdGfb8x9f7opJ9JAItMLahemic+3+l/Vp0onNm5vq/MEEROYA8HAq45F6impee7mA+I/+WtRFzef5fDDAzHAY2+vn723MzZ7YN/d7OTLlYT/KSPwZKlPoz2S/fqDSeyF9ln39dRJU3utc/T6qp299fO6u9TMk5WWo1ISvIcgH05fhRHjqUUgKQl1nI5WZnm+c8R0e3JKojImUob3GSb2GrJcC0UH5Ap7rOeJ6oBfMsPvPYOUwdeqgtVTEUJDNMWnal58IWF/3fD3phYhDBnlUDVnf+xIDLzbqhaENvfGpb3QV8OIaN2nOXsmrTxzJKa7rUQRPFiFo7UBk7FjJbW8tDbEl3djTAncRi50M4ikHhVWM+XwoZiRIWEnVbK+8vlVx/sPDXHPC6t9S/hRY8GHRG/sgFcQIcTSwdrJg1NGRZCBg/c+6LHyGzAzvJtisB2EasC1HqylWiTtBh0jhia2jLX4aln45rsBK8uOGIe9vo2pglTAVYGbKVzsQiK+6AWaUaWic92t9JU/7kSF1I+rORKBs4K/sgW3BzARw595UIYwOGF68lQRnTNbH9avwODc5eURu9PzWbBbLEWoWKDVh2+78FO624eQURqzaHaOhfpVo9MLtvF4/c315fWLn16qJY8+YpRMnaBaMCUCFaOUwlioUh5PSDcWqaZvMa2BcnerDjRa5fb4yJmnjyUzl2+I7f4T7Oa7dkwEJkxPloOfp7N5mubBNGCLZblPEm7lV9efGh1NZtqd/Di4yeJZbBtjm7hsns/Gl/6L+Rd62lrWbVxDcwAAAABJRU5ErkJggg==",
  stepfun: "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAABAAAAAQCAYAAAAf8/9hAAABwklEQVR4nH2Sz2oUQRDGfzXTu0sIARFBPOgheQlFEHyInLzqOQcR/yAsCTkYEUG8eRIMXnLxATz5Dp6EXBRv5pLdcXene0qqemZcV9eCZoau6q++r74SVmOsBesj5za4zYC7zBgFvzjWWwgXuSMf2JfmPwA590y/kZgQIQMo12jY4q3uSMk7KhIJ8fLUPsvfBiEw47POeUnZMWioUaYs2OICN5i3ZOul3toCiX+3OZR7dh08Wft1wZzEOYmKhkRggPQMumMREcY6tL/gF79p2oMSpaDhh1bs0RA9b0dRxGumHFhb0QwQPaHtv4EJkQkP5f3acX7Rkl3rlPUFagYktO+WKLivm2sBTiTZCYzVpvqplbLt00itznMWPNErjLjezyWxueSKBvbFSH91gCO97BKyjII3UvNYb8qAE0bAlDOFvVasgWiQF/rci41+zdV+VNahs3hCcksjp7yS42UlgSEPvLhb4J8sKCiIziNbLJTtXEbsavknQOyHlpdlyNDnUHGpt7irMbdseMsAWvGo1dztQvY6UvUAttQmwVZ5JQJP5WitVVmCcTJRxuAvW7ON/4ozSl7LHOU7Mz6ycAanq2W/APSmyvBsmMgTAAAAAElFTkSuQmCC",
  cohere: "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAABAAAAAQCAYAAAAf8/9hAAACwElEQVR4nI1TTYgUVxD+qur165lRN+viQSWGQE7CakBW3YAnhehBiTmEMSw55SC5CIIretBmxB9QCCQ5RRS8yMab/6IedDGYH0KIGAhZY0J2Dy46OLM/M93T/fpV6BlJJIfVgroU9VV99VUVoWcEQIeqH6wKjQ6pR8UDYNUi3jVPpFzEhFozDTf+8Nq1RoGjKIq4Vqv54V3bIxHZA6KBbrkFTFX/hNPq/W8u/9RNfa+645BdXD6SxgnUe78QXkHelqzJOumDdMmK9bRhZNubkge/k1CouScQFUwXJNAjgQwGgyy5DLORymuCC3ROXKRqEubaZK8krwL1gJoXLsLGhJYVdHJ87GrdaEA/+tylYBJ4eBBeZqHdjoCxNhRmQZ5lj1ySHf9+7Mo5RBH3RNy142S4qDyaxjG8ag6QQpVZhK21cJlDy7VuTsVTX9Yv/Xa9wERRZGq1mqOiytdPnsiZuemjzLS7ZOQN/0Il7/yzZtY41/LtsXtb7mQVWbyh3qmXJptTt98/vO5RFCmTKogIagAc2P3hu2cbfvnbllcaxdOmPrv/3eZ76+vJ7Gfzbn7nknJfoQXSNJ1PXPuTtXvfutgdwY1+PIJAjglpAMVYcPz8Pgfg18+nzvT3Lfs0TttoJ62Cl1OFVsJK0E7jBrNdTbq/uhosDxGIIHNAfx/y+t97b626Mb6mNPfz81bTqSoR/bctVc3LtiztLK4aEDbCMCPJHJgUSQYBDy3VdBqgXHvoYsL/3RKKdXUYjMddFYRMd8BAAsBMz7L9IctTMWKCoqNCfdfV5/2LBiRO48ksdXcZJy58i072BUQUVizmWw8QLvtq6x76a7Y9ezAQm5TDipRthV+4dFxnwoA+Gjrwzsy/f6P7R4ZheQBPG3fp9NW2FkdSq/lfTv0xWC4tHUzSFosRYg5mJiYnxnee2jRXfPI/CXxbLPH7xEcAAAAASUVORK5CYII=",
  meituan: "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAABAAAAAQCAYAAAAf8/9hAAACM0lEQVR4nI3Tz45URRgF8F/dvk5P93TrOMMfMaNOCJqBxLAQwwLXbHwBl+7c+gBoYlAfQnkI3RlYSAxgCAHDv0QDSIyAQcxkZpgZprvvrTJ1b8eIYuLJrVub+k6dU9/5AqRvHdBzQu2IWlfwbCQUxjouq30W3vFTSN97XXTanGVP+M/iv5PMYss9HcdLlY8NLVs3iUFZTM/F5rJ2/yeKscrzlmz6pMRb8UnDWwZCnSsCnYKUKMIzVEVlril4u4zJc0UpSA2JTh8V2U7oYsJ4QlURpmQzJZ0gxKhfFgU7O5z8kp0Rh1fY3OTCdU68z8UbXLjJ0l7G41bV3Qd8/gGvvZJtBtKY0Yi65uQXnL3MoMfqOn+s8+Z+Vvbz4qAleWmBR2vZdP4S3RmGfTa2mR/S6zYSDQeUHfYt8s25tmjPPPt2kZVnlFlBlr62xewMk5qypIo83mRc8car3LzLu8f4+V5bXNXTjsi/wJFDrD1mdYPbv3JwmcXFtgHX7rBrviXas8DOmPgXQdGyXbvdHjp/ig/f48dfeLTKCwO+/o77Dzn1FVdvcf0Oyy+3HQrpnFt1cGB9TVrYLTTJKRltMJnQm22V5XzkNsbIcE7qD4Q48nspqjoz0sI8cRrlNGoftptzkForT6FuLKSisJ3b+EMzPpWqCE26UifHKkrqdo+Tp5daVfQFwZWQzlvBGX1LzTD9H/Sw7Tccb1Kezjqo5yOVo6K56dT9ey6zssKW0iWVT8MxN/4EKB/gklkOAHoAAAAASUVORK5CYII=",
  xiaomi: "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAABAAAAAQCAYAAAAf8/9hAAABIUlEQVR4nM2SzS5EQRCFv5qMDGGYSEQINoJY2LG1mrfwdh7Bws9TSCQkjKWERIggMv7ukbrq3rRezFiJSjrd1V2nqs6phn9nkszXsJjqbPmDmSkJyhO5X1QxedbJ2DuSFoZ0MFcXlNQws0LSKrADnAHPQAt4CUwR/hJwDfTNbN+xze9EZbtPwCZwCqwDi4AnPQI6wAxwE3fnNScFb0lrwEMA+7E7oA28A1fAKzAbHfR+iC2plZxHJY1kvNuSNnI9LNFgC9gGxoEJ4ASYjg58HQIrwC2wV4LNikYyqnngLvi9AcvAfWgyFu8HwJQDqw6aobDbJdADPkJpT3xsZo+SLgAfXRfYraoPGjUJ94G/sn6sAmMiTq28znyf2OevKv+ZfQFBY4uSbFFcHgAAAABJRU5ErkJggg==",
  opencode: "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAABAAAAAQCAYAAAAf8/9hAAAA3klEQVR4nK1TSw6EIAx9jHVp1Og13Hj/M7jxGho1ulPDpM1AgInM9yWE0kc/tEUB0HCglEIMWnvXwbd9zYegMHqe57I/RXrolmXxOHJJNu66DkVRIEkS+xzmzvPEPM9o21Z2Y0NhlLqukWUZ1nX19GVZgoieakTugT3yYuOmaSRdBmfW973lLx0wTIRxHLFtm8jHcXhc1IFBmqbWgOUr3PAj6IrY992+l+W3HWitJfWqqqTqpoiGizpQSsniNnLVXZjWvmzjMAxS9XCQpmmSAYr+hW9G+b+fyUSKIczsDjhjgYpo95v+AAAAAElFTkSuQmCC",
  antigravity: "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAABAAAAAQCAYAAAAf8/9hAAADCUlEQVR4nIVTXWxURRT+zszeXXa3dMuypbRQSjF2qy3UmjQYX6AJQRMtUhLjDz74IjHxzY1EkgVZNPEHGsIDjwZ9MjExtewD0URDSIUCgkjRoNJIU5K2LG3Zu3t7d/fOnWNmaZtaHzzJZObL+b6Zb86ZIawIZhAR+Pr1TZb7R6g3fld4ao0a3vr2mMcAEcDL+WI5yGQe4S9GetbdmU6c88rhL6UTPr3hUt1X5ZefbjS5Eys0Yjmwj6TMEZwvRwfmVGzHTLF+Lu/V+doL7xJu+KQ5PXXo0L8c0+Kib7BPZvuz/seX+7tdNzCsZyMP1k4H1OZ7nn5s0kHzjNNQW6o8L7/78WK2v1/2DQ76RhdY3KBzbSdlkUWulNhf9GKR+coa8YCj0glVUKkp+H4pJxJi9lUAF19U6r8OTJy+8br101Ty2kO34XE335gPFlarRAGqNW/rpD0daSlOTsbsuWe7hk65iwUVRpjiVHX+/l5357SzuS1nt5fm3DaZU0kxIZKBP8Nbg6O13ep2XXfrnaZtXYZ79qUhsXSF4cwrAhjQ9+eTO7xKfchxm2wuxaPSr4mw8RhURU11BT8Qj8bV7E4AIz9vW0cYWujCZdGjzewUm3rdwkbPn2+s9f2aWV/hTFnj86IIzNy34onxSLO6G9nSa7gfHnumWkQCM4GIW8782hB0EyMo1zeTZ40KiT23UzRhSE8e5/URjW+jhJ6YRs7yePs3h8V4Os1CbM9clYbE8xt2qkp8vVaW4wNvGHFLZiJoxu/v0ZTysN9h2HkLCTtEu6s1kxBi0T4q0ReIV62Cxqmxg/Rbx4G/rPEPmitmdLzF1o00jfkan7kSssDYy8x0RUJX27jpRPkpkPW10DRT4+jnbglRxGGYX7Hw7pnSadBQHCEq4zwB7Uzou/k+XRBPHHUiJMU+Ypoi4J1bR6Vd1SyJq6C6Hn2XXEk4oIEJ1niz/VOOUctJtxeQXcKzfvj7II3iGAscoUfXWhkLuY5PuAsarxHhF7Qdf9hkXCwR/i8WOFsGONrxEbf+A3/3VYRwYfX/AAAAAElFTkSuQmCC",
};

export function normalizeSourceId(
  raw?: string | null,
  iconKey?: string,
): { sourceKey: string; resolvedIconKey?: string } {
  const s = String(raw || "").trim();
  const lower = s.toLowerCase();
  const ik = iconKey?.trim().toLowerCase();

  if (
    ik === "ccswitch" ||
    lower === "ccswitch" ||
    lower === "cc-switch" ||
    lower.includes(".zclaude")
  ) {
    return { sourceKey: "claude", resolvedIconKey: "ccswitch" };
  }
  if (!lower) {
    return { sourceKey: "", resolvedIconKey: iconKey };
  }
  if (lower === "all" || lower === "native") {
    return { sourceKey: lower, resolvedIconKey: iconKey };
  }
  if (
    lower === "claude" ||
    lower.startsWith("claude") ||
    lower.includes("claudeagent") ||
    lower.includes("anthropic")
  ) {
    return { sourceKey: "claude", resolvedIconKey: iconKey };
  }
  if (
    lower === "codex" ||
    lower.startsWith("codex") ||
    lower.includes("codexcli") ||
    lower.startsWith("openai")
  ) {
    return { sourceKey: "codex", resolvedIconKey: iconKey };
  }
  if (
    lower === "antigravity" ||
    lower.startsWith("antigravity") ||
    lower === "agy" ||
    lower.startsWith("agy_") ||
    lower.startsWith("agy-") ||
    lower.includes("jetski")
  ) {
    return { sourceKey: "antigravity", resolvedIconKey: iconKey };
  }
  if (lower === "opencode" || lower.startsWith("opencode")) {
    return { sourceKey: "opencode", resolvedIconKey: iconKey };
  }
  if (
    lower === "omp" ||
    lower.startsWith("omp_") ||
    lower.startsWith("omp-") ||
    lower.includes("oh-my-pi") ||
    lower.includes("oh_my_pi")
  ) {
    return { sourceKey: "omp", resolvedIconKey: iconKey };
  }
  if (
    lower === "pi" ||
    lower === "pi-cli" ||
    lower === "pi_cli" ||
    lower.startsWith("pi_") ||
    lower.startsWith("pi-")
  ) {
    return { sourceKey: "pi", resolvedIconKey: iconKey };
  }
  if (lower === "t3" || lower.startsWith("t3_") || lower.startsWith("t3-") || lower === "t3code") {
    return { sourceKey: "t3", resolvedIconKey: iconKey };
  }
  if (lower.startsWith("devin") || lower.includes("cognition")) {
    return { sourceKey: "devin", resolvedIconKey: "cognition" };
  }
  if (lower.startsWith("grok") || lower === "xai") {
    return { sourceKey: "grok", resolvedIconKey: "grok" };
  }
  return { sourceKey: lower, resolvedIconKey: iconKey };
}

export function sourceDisplayName(source: string, iconKey?: string): string {
  const { sourceKey, resolvedIconKey } = normalizeSourceId(source, iconKey);
  if (resolvedIconKey === "ccswitch") return "Claude Code (自定义配置根)";
  switch (sourceKey) {
    case "all":
    case "native":
      return "全部来源";
    case "claude":
      return "Claude Code";
    case "codex":
      return "Codex";
    case "opencode":
      return "OpenCode";
    case "omp":
      return "Oh My Pi";
    case "pi":
      return "Pi";
    case "antigravity":
      return "Antigravity";
    case "t3":
      return "T3 Code";
    case "devin":
      return "Devin";
    case "grok":
      return "Grok";
    default:
      return source || "未知来源";
  }
}

export function formatProviderLabel(
  providerOrDriver?: string | null,
  iconKey?: string,
): string {
  if (!providerOrDriver) return "未知执行器";
  const raw = String(providerOrDriver).trim();
  if (!raw) return "未知执行器";
  const { sourceKey, resolvedIconKey } = normalizeSourceId(raw, iconKey);
  const base = sourceDisplayName(sourceKey, resolvedIconKey);
  if (base !== raw && base !== "未知来源") {
    const zMatch = /\((\.[^)]+)\)/.exec(raw);
    if (zMatch && resolvedIconKey === "ccswitch") {
      return `Claude Code (${zMatch[1]})`;
    }
    return base;
  }
  return raw;
}

export function vendorIconKey(modelOrVendor?: string | null): string | null {
  if (!modelOrVendor) return null;
  const s = String(modelOrVendor).toLowerCase().trim();
  if (!s) return null;
  if (
    s.includes("swe") ||
    s.includes("cognition") ||
    s.includes("compactor") ||
    s.includes("devin")
  ) {
    return "cognition";
  }
  if (
    s.includes("claude") ||
    s.includes("anthropic") ||
    s.includes("sonnet") ||
    s.includes("opus") ||
    s.includes("haiku") ||
    s.includes("fable")
  ) {
    return "claude";
  }
  if (
    s.includes("gpt") ||
    s.includes("openai") ||
    s.includes("codex") ||
    s.includes("astra") ||
    /(?:^|[/-])o[134](?:$|[-_])/.test(s)
  ) {
    return "openai";
  }
  if (
    s.includes("gemini") ||
    s.includes("google") ||
    s.includes("helium") ||
    s.includes("carbon") ||
    s.includes("argon")
  ) {
    return "gemini";
  }
  if (s.includes("deepseek")) {
    return "deepseek";
  }
  if (s.includes("zhipu") || s.includes("glm") || s.includes("chatglm")) {
    return "zhipu";
  }
  if (
    s.includes("qwen") ||
    s.includes("alibaba") ||
    s.includes("aliyun") ||
    s.includes("qwq")
  ) {
    return "qwen";
  }
  if (s.includes("meta") || s.includes("llama")) {
    return "meta";
  }
  if (s.includes("mistral") || s.includes("codestral")) {
    return "mistral";
  }
  if (s.includes("kimi") || s.includes("moonshot")) {
    return "kimi";
  }
  if (s.includes("minimax") || s.includes("abab")) {
    return "minimax";
  }
  if (
    s.includes("doubao") ||
    s.includes("bytedance") ||
    s.includes("volcengine")
  ) {
    return "doubao";
  }
  if (s.includes("grok") || s.includes("xai")) {
    return "grok";
  }
  if (
    s.includes("hunyuan") ||
    s.includes("tencent") ||
    s.includes("hy3") ||
    s.includes("hy4")
  ) {
    return "hunyuan";
  }
  if (s.includes("stepfun") || s.includes("step")) {
    return "stepfun";
  }
  if (s.includes("cohere") || s.includes("command")) {
    return "cohere";
  }
  if (s.includes("meituan") || s.includes("longcat")) {
    return "meituan";
  }
  if (s.includes("xiaomi") || s.includes("mimo")) {
    return "xiaomi";
  }
  if (s.includes("opencode")) {
    return "opencode";
  }
  if (s.includes("antigravity") || s.includes("agy")) {
    return "antigravity";
  }
  return null;
}

export function dominantModelId(
  models?: string[],
  perModel?: Record<string, ModelUsage>,
): string {
  const entries = Object.entries(perModel || {});
  if (entries.length > 0) {
    let best = entries[0][0];
    let bestTok = -1;
    for (const [k, u] of entries) {
      const tok =
        (u.input_tokens || 0) +
        (u.cache_creation_input_tokens || 0) +
        (u.cache_read_input_tokens || 0) +
        (u.output_tokens || 0);
      if (tok > bestTok) {
        bestTok = tok;
        best = k;
      }
    }
    return best;
  }
  return models && models.length > 0 ? models[0] : "";
}

function capWord(w: string): string {
  if (!w) return "";
  const lw = w.toLowerCase();
  if (lw === "gpt") return "GPT";
  if (lw === "glm") return "GLM";
  if (lw === "qwq") return "QwQ";
  if (lw === "r1" || lw === "r2" || /^v\d/.test(lw)) return w.toUpperCase();
  if (/^\d+[bmk]$/i.test(w)) return w.toUpperCase();
  return w.charAt(0).toUpperCase() + w.slice(1).toLowerCase();
}

export function shortenModelId(raw: string): string {
  if (!raw) return "";
  const stripped = raw
    .trim()
    .replace(/^(?:models|anthropic|openai|google|deepseek|qwen|xai|moonshot|zhipu)\//i, "")
    .replace(/-(?:20\d{2}-\d{2}-\d{2}|20\d{6})$/i, "")
    .replace(/-(?:preview(?:-\d{2}-\d{2})?|latest|exp(?:-\d{4})?)$/i, "");

  // 1. Anthropic Claude (claude-sonnet-4-6 / claude-3-5-sonnet / claude-fable-5-2)
  const mClaude = /^claude-(opus|sonnet|haiku|fable)-(\d+)(?:[-.](\d+))?/i.exec(
    stripped,
  );
  if (mClaude) {
    const tier = capWord(mClaude[1]);
    return mClaude[3]
      ? `${tier} ${mClaude[2]}.${mClaude[3]}`
      : `${tier} ${mClaude[2]}`;
  }
  const mClaudeAlt = /^claude-(\d+)[-.](\d+)-(opus|sonnet|haiku|fable)/i.exec(
    stripped,
  );
  if (mClaudeAlt) {
    return `${capWord(mClaudeAlt[3])} ${mClaudeAlt[1]}.${mClaudeAlt[2]}`;
  }

  // 2. OpenAI GPT & o-series (gpt-5.2-codex -> GPT-5.2 Codex, gpt-6.3-astra -> GPT-6.3 Astra, gpt-4o-mini -> GPT-4o Mini)
  const mGpt = /^gpt-([\d.]+o?)(?:-(.+))?$/i.exec(stripped);
  if (mGpt) {
    const ver = mGpt[1];
    const rest = mGpt[2]
      ? mGpt[2]
          .split(/[-_]+/)
          .filter(Boolean)
          .map(capWord)
          .join(" ")
      : "";
    return rest ? `GPT-${ver} ${rest}` : `GPT-${ver}`;
  }
  if (/^o[134](?:-(?:mini|pro|high|codex))?$/i.test(stripped)) {
    return stripped.toLowerCase();
  }
  if (/^codex-/i.test(stripped)) {
    const rest = stripped
      .slice(6)
      .split(/[-_]+/)
      .filter(Boolean)
      .map(capWord)
      .join(" ");
    return `Codex ${rest}`.trim();
  }

  // 3. Google Gemini (gemini-3.1-pro -> Gemini 3.1 Pro, gemini-4-helium -> Gemini 4 Helium)
  const mGemini = /^gemini-(.+)$/i.exec(stripped);
  if (mGemini) {
    const rest = mGemini[1]
      .split(/[-_]+/)
      .filter(Boolean)
      .map(capWord)
      .join(" ");
    return `Gemini ${rest}`;
  }

  // 4. DeepSeek (deepseek-reasoner -> DeepSeek R1, deepseek-v4.1-flash -> DeepSeek V4.1 Flash)
  const mDs = /^deepseek-(.+)$/i.exec(stripped);
  if (mDs) {
    const tail = mDs[1].toLowerCase();
    if (tail === "reasoner") return "DeepSeek R1";
    const rest = mDs[1]
      .split(/[-_]+/)
      .filter(Boolean)
      .map(capWord)
      .join(" ");
    return `DeepSeek ${rest}`;
  }

  // 5. Qwen / Grok / Kimi / GLM
  const mQwen = /^(qwen[\d.]*)-(.+)$/i.exec(stripped);
  if (mQwen) {
    const head = `Qwen${mQwen[1].slice(4)}`;
    const rest = mQwen[2]
      .replace(/-plus$/i, "+")
      .split(/[-_]+/)
      .filter(Boolean)
      .map((w) => (w.endsWith("+") ? `${capWord(w.slice(0, -1))}+` : capWord(w)))
      .join(" ");
    return `${head} ${rest}`;
  }
  const mGrok = /^grok-(.+)$/i.exec(stripped);
  if (mGrok) {
    return `Grok ${mGrok[1].split(/[-_]+/).map(capWord).join(" ")}`;
  }
  const mGlm = /^glm-(.+)$/i.exec(stripped);
  if (mGlm) {
    return `GLM-${mGlm[1]}`;
  }
  const mKimi = /^kimi-(.+)$/i.exec(stripped);
  if (mKimi) {
    return `Kimi ${mKimi[1].split(/[-_]+/).map(capWord).join(" ")}`;
  }

  return stripped.length > 22 ? `${stripped.slice(0, 21)}…` : stripped;
}

export function SourceIcon({
  source,
  iconKey,
  size = 16,
  title,
  className = "",
}: {
  source: string;
  iconKey?: string;
  size?: number;
  title?: string;
  className?: string;
}) {
  const { sourceKey, resolvedIconKey } = normalizeSourceId(source, iconKey);
  const uri =
    (resolvedIconKey && SOURCE_ICON_DATA[resolvedIconKey]) ||
    SOURCE_ICON_DATA[sourceKey] ||
    (resolvedIconKey && VENDOR_ICON_DATA[resolvedIconKey]) ||
    VENDOR_ICON_DATA[sourceKey] ||
    (vendorIconKey(source) ? VENDOR_ICON_DATA[vendorIconKey(source)!] : undefined);
  const tip = title ?? formatProviderLabel(source, iconKey);
  // Official OpenAI Codex 6-lobe mark with prompt cutout (distinct from OpenAI's hollow knot model icon)
  if (sourceKey === "codex" && !resolvedIconKey) {
    return (
      <svg
        width={size}
        height={size}
        viewBox="0 0 24 24"
        fill="currentColor"
        fillRule="evenodd"
        className={`brand-icon ${className}`.trim()}
        style={{ width: size, height: size, color: "#e4e4e7" }}
        role="img"
        aria-label={tip}
      >
        <title>{tip}</title>
        <path
          clipRule="evenodd"
          d="M8.086.457a6.105 6.105 0 013.046-.415c1.333.153 2.521.72 3.564 1.7a.117.117 0 00.107.029c1.408-.346 2.762-.224 4.061.366l.063.03.154.076c1.357.703 2.33 1.77 2.918 3.198.278.679.418 1.388.421 2.126a5.655 5.655 0 01-.18 1.631.167.167 0 00.04.155 5.982 5.982 0 011.578 2.891c.385 1.901-.01 3.615-1.183 5.14l-.182.22a6.063 6.063 0 01-2.934 1.851.162.162 0 00-.108.102c-.255.736-.511 1.364-.987 1.992-1.199 1.582-2.962 2.462-4.948 2.451-1.583-.008-2.986-.587-4.21-1.736a.145.145 0 00-.14-.032c-.518.167-1.04.191-1.604.185a5.924 5.924 0 01-2.595-.622 6.058 6.058 0 01-2.146-1.781c-.203-.269-.404-.522-.551-.821a7.74 7.74 0 01-.495-1.283 6.11 6.11 0 01-.017-3.064.166.166 0 00.008-.074.115.115 0 00-.037-.064 5.958 5.958 0 01-1.38-2.202 5.196 5.196 0 01-.333-1.589 6.915 6.915 0 01.188-2.132c.45-1.484 1.309-2.648 2.577-3.493.282-.188.55-.334.802-.438.286-.12.573-.22.861-.304a.129.129 0 00.087-.087A6.016 6.016 0 015.635 2.31C6.315 1.464 7.132.846 8.086.457zm-.804 7.85a.848.848 0 00-1.473.842l1.694 2.965-1.688 2.848a.849.849 0 001.46.864l1.94-3.272a.849.849 0 00.007-.854l-1.94-3.393zm5.446 6.24a.849.849 0 000 1.695h4.848a.849.849 0 000-1.696h-4.848z"
        />
      </svg>
    );
  }
  if (!uri) {
    return (
      <span
        className={`brand-icon-fallback ${className}`.trim()}
        style={{ width: size, height: size, fontSize: Math.max(9, size - 6) }}
        title={tip}
      >
        {(sourceKey || source || "?").slice(0, 2).toUpperCase()}
      </span>
    );
  }
  return (
    <img
      src={uri}
      alt={tip}
      title={tip}
      width={size}
      height={size}
      className={`brand-icon ${className}`.trim()}
      style={{ width: size, height: size }}
      draggable={false}
    />
  );
}

export function VendorIcon({
  model,
  size = 15,
  title,
  className = "",
  showFallback = false,
}: {
  model?: string | null;
  size?: number;
  title?: string;
  className?: string;
  showFallback?: boolean;
}) {
  const key = vendorIconKey(model);
  const uri = key ? VENDOR_ICON_DATA[key] : undefined;
  const tip = title ?? (model || undefined);
  if (!uri) {
    if (!showFallback || !model) return null;
    return (
      <span
        className={`brand-icon-fallback ${className}`.trim()}
        style={{ width: size, height: size, fontSize: Math.max(8, size - 6) }}
        title={tip}
      >
        {String(model).trim().slice(0, 2).toUpperCase()}
      </span>
    );
  }
  return (
    <img
      src={uri}
      alt={model || key || ""}
      title={tip}
      width={size}
      height={size}
      className={`brand-icon ${className}`.trim()}
      style={{ width: size, height: size }}
      draggable={false}
    />
  );
}
