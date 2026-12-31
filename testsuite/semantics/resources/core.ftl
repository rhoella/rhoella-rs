hello = Hello, { $name }!

greeting = Welcome to { -product } { $version }.

-product = Metanorma

ref-msg = See { hello } and { greeting }.

multiline =
    This is line one with { $thing }.
    This is line two with extra   spaces.

selector =
    { $count ->
        [one] One item.
        [3] Exactly three items.
       *[other] { $count } items.
    }

nested-select =
    { $role ->
        [admin] { $count -> 
            [one] One admin item.
           *[other] { $count } admin items.
        }
       *[user] user view
    }

escaped = \{ literal \} and \\ backslash and \{ $name \}

empty =

only-continuation =
    line a
    line b

trailing-space = ends here   

selector-cycle-self =
    { selector-cycle-self ->
       *[key] Value
    }

selector-cycle-indirect-a =
    { selector-cycle-indirect-b ->
        [x] X
       *[y] Y
    }

selector-cycle-indirect-b = { selector-cycle-indirect-a }
